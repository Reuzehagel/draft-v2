// Paste pipeline (PasteMode::Clipboard):
//   1. Take the app-wide clipboard lock — two quick dictations must not
//      interleave their set/restore steps.
//   2. Snapshot existing clipboard text — unless it's residue from our own
//      previous paste (restoring that would re-paste an old transcript).
//   3. Put the transcript on the clipboard.
//   4. Wait for physically-held modifier keys to clear, then synthesize
//      Ctrl+V into the foreground window.
//   5. After RESTORE_DELAY, restore the snapshot — but only if the clipboard
//      still holds our transcript.
//
// Fallback path (PasteMode::Unicode): bypass clipboard entirely and
// synthesize each character via SendInput with KEYEVENTF_UNICODE. Useful
// for hosts that swallow Ctrl+V (some RDP/Citrix sessions). Slower and
// triggers per-key handlers, so it's opt-in via config.

use anyhow::{Context, Result};

use crate::config::PasteMode;
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN,
    VK_RWIN, VK_SHIFT, VK_V,
};

/// How long the target app gets to consume the Ctrl+V before the original
/// clipboard is put back. SendInput only queues the keystroke — the app reads
/// the clipboard whenever its message loop processes the paste, and Electron
/// hosts under load have been seen taking >150 ms. Lose that race and the app
/// pastes the restored (stale) text instead of the fresh transcript.
const RESTORE_DELAY: Duration = Duration::from_millis(500);

/// Upper bound on waiting for the user to let go of modifier keys. Beyond
/// this we inject anyway and log, so a stuck key can't wedge a paste forever.
const MODIFIER_RELEASE_TIMEOUT: Duration = Duration::from_millis(1000);

/// How long a clipboard owner change gets to propagate before the Ctrl+V:
/// the foreground app has to read the new contents, not the old.
const CLIPBOARD_SETTLE: Duration = Duration::from_millis(30);

/// App-wide clipboard gate. Holding the lock serializes every clipboard touch
/// in this process. The value is the last transcript we left on the clipboard,
/// used to avoid "restoring" our own residue on the next paste.
static CLIPBOARD_STATE: Mutex<Option<String>> = Mutex::new(None);

/// Deliver `text` to the foreground window. `on_sent` fires as soon as the
/// synthetic input has been handed to the OS — before any clipboard-restore
/// housekeeping — so the caller can flash success without waiting out
/// RESTORE_DELAY, with the contract of `deliver::Desk::paste`.
pub fn deliver_text(
    text: &str,
    mode: PasteMode,
    restore_clipboard: bool,
    on_sent: impl FnOnce(),
) -> Result<()> {
    match mode {
        PasteMode::Clipboard => paste_via_clipboard(text, restore_clipboard, on_sent),
        PasteMode::Unicode => type_unicode(text, on_sent),
    }
}

/// Put `text` on the clipboard without pasting. Recovery actions (e.g. the
/// tray "Copy last transcription") go through here so every clipboard write
/// stays inside this module — and behind the same lock as the paste pipeline.
pub fn set_clipboard(text: &str) -> Result<()> {
    let _state = CLIPBOARD_STATE.lock();
    let mut cb = arboard::Clipboard::new().context("open clipboard")?;
    cb.set_text(text).context("write to clipboard")
}

fn paste_via_clipboard(text: &str, restore: bool, on_sent: impl FnOnce()) -> Result<()> {
    let mut last_pasted = CLIPBOARD_STATE.lock();

    let mut cb = arboard::Clipboard::new().context("open clipboard")?;
    // Snapshot for restore — but never our own previous transcript. Whenever a
    // restore is skipped (snapshot empty or non-text), the pasted transcript
    // stays on the clipboard; treating that residue as user content and
    // restoring it mid-race is exactly how an old dictation reappears.
    let saved = if restore {
        cb.get_text()
            .ok()
            .filter(|prev| last_pasted.as_deref() != Some(prev.as_str()))
    } else {
        None
    };

    cb.set_text(text).context("write to clipboard")?;
    drop(cb);
    *last_pasted = Some(text.to_owned());

    std::thread::sleep(CLIPBOARD_SETTLE);
    wait_for_modifier_release();
    send_ctrl_v()?;
    on_sent();

    if let Some(prev) = saved {
        std::thread::sleep(RESTORE_DELAY);
        // Best-effort restore, and only if the clipboard still holds our
        // transcript — if anything else wrote in the meantime (another
        // dictation, a user copy), stomping it would lose data.
        match arboard::Clipboard::new() {
            Ok(mut cb2) => {
                if cb2.get_text().ok().as_deref() == Some(text) {
                    match cb2.set_text(prev) {
                        Ok(()) => *last_pasted = None,
                        Err(e) => tracing::warn!(error = %e, "failed to restore the clipboard"),
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "failed to open the clipboard to restore it"),
        }
    }
    Ok(())
}

/// Block until no modifier key is physically held (or the timeout passes).
/// Transcription often finishes ~100–250 ms after the hotkey is released, so
/// the user may still be holding part of the combo (Ctrl on the default
/// binding, Shift/Alt on custom ones). A V injected then arrives as
/// Ctrl+Shift+V etc. — a different action in many apps — and in Unicode mode
/// every character would become a shortcut chord.
fn wait_for_modifier_release() {
    const MODIFIERS: [VIRTUAL_KEY; 5] = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
    let deadline = Instant::now() + MODIFIER_RELEASE_TIMEOUT;
    loop {
        let held = MODIFIERS
            .iter()
            .any(|&vk| (unsafe { GetAsyncKeyState(vk.0 as i32) } as u16) & 0x8000 != 0);
        if !held {
            return;
        }
        if Instant::now() >= deadline {
            tracing::warn!("modifier key still held at paste time; injecting anyway");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn type_unicode(text: &str, on_sent: impl FnOnce()) -> Result<()> {
    let inputs = unicode_inputs(text);
    if inputs.is_empty() {
        on_sent();
        return Ok(());
    }
    wait_for_modifier_release();
    let n = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        anyhow::bail!("SendInput sent {} of {} unicode events", n, inputs.len());
    }
    on_sent();
    Ok(())
}

/// The keystrokes that type `text`. Per character: one keydown + one keyup
/// with KEYEVENTF_UNICODE; surrogate pairs need to be emitted as two separate
/// inputs.
fn unicode_inputs(text: &str) -> Vec<INPUT> {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(text.encode_utf16().count() * 2);
    let mut utf16 = [0u16; 2];
    for ch in text.chars() {
        match ch {
            // A literal LF (wScan 0x0A) is a control char most edit controls
            // ignore — emit a real Return keystroke instead. Skip CR so CRLF
            // collapses to a single newline.
            '\r' => {}
            '\n' => {
                inputs.push(key_event(VK_RETURN, false));
                inputs.push(key_event(VK_RETURN, true));
            }
            _ => {
                for unit in ch.encode_utf16(&mut utf16) {
                    inputs.push(unicode_event(*unit, false));
                    inputs.push(unicode_event(*unit, true));
                }
            }
        }
    }
    inputs
}

fn send_ctrl_v() -> Result<()> {
    let inputs = [
        key_event(VK_CONTROL, false),
        key_event(VK_V, false),
        key_event(VK_V, true),
        key_event(VK_CONTROL, true),
    ];
    let n = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        anyhow::bail!("SendInput sent {} of {} events", n, inputs.len());
    }
    Ok(())
}

fn key_event(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let flags = if key_up {
        KEYEVENTF_KEYUP
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn unicode_event(unit: u16, key_up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (wVk, wScan, key up) for each input — what the target app sees.
    fn keys(text: &str) -> Vec<(u16, u16, bool)> {
        unicode_inputs(text)
            .iter()
            .map(|i| {
                // SAFETY: `unicode_inputs` builds only INPUT_KEYBOARD inputs,
                // so `ki` is the variant that was written.
                let ki = unsafe { i.Anonymous.ki };
                assert_eq!(i.r#type, INPUT_KEYBOARD);
                (ki.wVk.0, ki.wScan, ki.dwFlags.contains(KEYEVENTF_KEYUP))
            })
            .collect()
    }

    /// Each character is a press and a release of its own code unit.
    #[test]
    fn a_character_is_typed_as_its_unicode_unit() {
        assert_eq!(
            keys("hé"),
            [
                (0, 'h' as u16, false),
                (0, 'h' as u16, true),
                (0, 0xE9, false),
                (0, 0xE9, true)
            ]
        );
    }

    /// A line break is a real Return, whichever convention the transcript
    /// uses: a CRLF must not become two lines.
    #[test]
    fn a_line_break_is_one_return_whatever_its_convention() {
        let ret = VK_RETURN.0;
        let expected = [(ret, 0, false), (ret, 0, true)];
        assert_eq!(keys("\n"), expected);
        assert_eq!(keys("\r\n"), expected);
    }

    /// Outside the BMP a character is two UTF-16 units, sent in order.
    #[test]
    fn an_emoji_is_typed_as_its_surrogate_pair() {
        assert_eq!(
            keys("😀"),
            [
                (0, 0xD83D, false),
                (0, 0xD83D, true),
                (0, 0xDE00, false),
                (0, 0xDE00, true)
            ]
        );
    }

    #[test]
    fn nothing_to_type_is_no_input() {
        assert!(unicode_inputs("").is_empty());
        assert!(unicode_inputs("\r").is_empty());
    }
}
