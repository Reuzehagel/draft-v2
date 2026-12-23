// `draft.exe --settings-preview <dir>`: open the settings window over sample
// data, show each pane in rail order, and save each as
// `<dir>/<pass>/<nn>-<pane>.png`, then close. The passes are `dark`, `light`
// and `min` (dark, at the window's minimum size). The pixels are the window's
// own, copied out of it by Windows (`PrintWindow`), so a review of the PNGs is
// a review of the window.
//
// The sample config, keys, history and devices are made up, never the user's,
// so the PNGs are the same on every machine and safe to publish.
//
// Rows that only appear in some states (a pinned display, a missing key, a
// typed model id) are shot too, as `<nn>-<pane>-<state>.png`: each state is
// set through the form's own methods, on a fresh sample form. Nothing is ever
// saved, and the close isn't held by the unsaved prompt.

use super::state::{Form, ModelPick};
use super::theme::{WINDOW_H, WINDOW_MIN_H, WINDOW_MIN_W, WINDOW_W};
use super::{open_window, Opened, Pane, Settings};
use crate::config::{
    Accent, Activation, ChatBackend, Config, MonitorPolicy, Provider, Replacement,
};
use crate::history::Entry;
use crate::llm;
use crate::secrets::{KeySlot, KeySource};
use gpui::{px, size, App, AsyncApp, WindowAppearance, WindowHandle};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// How long a pane is shown before it is captured.
const SETTLE: Duration = Duration::from_millis(450);

/// Each pass is every shot again, into its own folder.
const PASSES: [(&str, WindowAppearance, bool); 3] = [
    ("dark", WindowAppearance::Dark, false),
    ("light", WindowAppearance::Light, false),
    ("min", WindowAppearance::Dark, true),
];

fn sample_config() -> Config {
    Config {
        provider: Provider::Mistral,
        replacements: vec![Replacement {
            from: "draft app".into(),
            to: "Draft".into(),
            whole_word: true,
            case_sensitive: false,
            enabled: true,
        }],
        vocabulary: vec!["Draft".into(), "Parakeet".into(), "kubectl".into()],
        ..Config::default()
    }
}

/// Mistral's and Groq's keys stored, the rest absent.
fn sample_form() -> Form {
    let keys = KeySlot::ALL.into_iter().map(|s| {
        if matches!(s, KeySlot::Mistral | KeySlot::Groq) {
            (s, Some("preview".to_string()), KeySource::Keyring)
        } else {
            (s, None, KeySource::Absent)
        }
    });
    Form::new(sample_config(), keys, false)
}

fn sample_opened() -> Opened {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let entry = |ago: i64, provider: Provider, text: &str| Entry {
        ts: now - ago,
        text: text.into(),
        provider: provider.id().into(),
    };
    Opened {
        form: sample_form(),
        // Oldest first, as `history::load` returns it.
        history: vec![
            entry(
                90_000,
                Provider::LocalParakeet,
                "Remind me to order more coffee.",
            ),
            entry(
                7_200,
                Provider::Mistral,
                "The build passes locally, but the release job still needs the \
                 signing key before it can publish the installer.",
            ),
            entry(
                300,
                Provider::Mistral,
                "Can we move the review to Thursday afternoon?",
            ),
        ],
        input_devices: vec![
            "Microphone (USB Audio Device)".into(),
            "Headset Microphone (Bluetooth)".into(),
        ],
        displays: vec![
            (r"\\?\DISPLAY#SAMPLE#1".into(), "DELL U2723QE".into()),
            (r"\\?\DISPLAY#SAMPLE#2".into(), "Built-in display".into()),
        ],
        model_present: true,
    }
}

#[derive(Clone, Copy)]
struct Shot {
    pane: Pane,
    /// Appended to the file name; empty for the pane as configured.
    state: &'static str,
    set: fn(&mut Form),
}

/// The one state that isn't the form's: the local model not downloaded.
const NO_MODEL: &str = "no-model";

/// The states worth a look beyond the pane as configured: each shows rows
/// the user's own config may never reach.
const STATES: &[Shot] = &[
    Shot {
        pane: Pane::Recording,
        state: "hold",
        set: |form| form.cfg.activation = Activation::Hold,
    },
    Shot {
        pane: Pane::Recording,
        state: "repaste",
        set: |form| form.cfg.repaste = true,
    },
    Shot {
        pane: Pane::Pill,
        state: "resident",
        set: |form| form.cfg.pill.resident = true,
    },
    Shot {
        pane: Pane::Pill,
        state: "pinned",
        set: |form| form.cfg.pill.monitor = MonitorPolicy::Pinned,
    },
    Shot {
        pane: Pane::Transcription,
        state: "local",
        set: |form| form.cfg.provider = Provider::LocalParakeet,
    },
    Shot {
        pane: Pane::Transcription,
        state: NO_MODEL,
        set: |_| {},
    },
    Shot {
        pane: Pane::Transcription,
        state: "reson8",
        set: |form| form.cfg.provider = Provider::Reson8,
    },
    Shot {
        pane: Pane::Commands,
        state: "no-key",
        set: |form| {
            form.cfg.push_to_command = true;
            form.keys.set(KeySlot::Cerebras, String::new());
            form.choose_backend(ChatBackend::Cerebras);
            let default = llm::default_model(ChatBackend::Cerebras);
            form.choose_model(ModelPick::Listed(default));
        },
    },
    Shot {
        pane: Pane::Commands,
        state: "other",
        set: |form| {
            form.keys.set(KeySlot::Cerebras, "preview".into());
            form.choose_backend(ChatBackend::Cerebras);
            form.choose_model(ModelPick::Other);
        },
    },
    Shot {
        pane: Pane::Commands,
        state: "groq",
        set: |form| form.choose_backend(ChatBackend::Groq),
    },
    Shot {
        pane: Pane::System,
        state: "windows-accent",
        set: |form| form.cfg.accent = Accent::Windows,
    },
    Shot {
        pane: Pane::System,
        state: "custom-accent",
        set: |form| {
            form.cfg.accent = Accent::Custom;
            form.cfg.accent_color = "#3b82f6".into();
        },
    },
];

/// Every pane as configured, then each state after its pane, in rail
/// order.
fn shots() -> Vec<Shot> {
    Pane::ALL
        .iter()
        .flat_map(|&pane| {
            let plain = Shot {
                pane,
                state: "",
                set: |_| {},
            };
            std::iter::once(plain).chain(STATES.iter().filter(move |s| s.pane == pane).copied())
        })
        .collect()
}

fn file_name(n: usize, shot: &Shot) -> String {
    let pane = shot.pane.label().to_lowercase();
    match shot.state {
        "" => format!("{:02}-{pane}.png", n + 1),
        state => format!("{:02}-{pane}-{state}.png", n + 1),
    }
}

pub fn run(dir: PathBuf) -> anyhow::Result<()> {
    let failed: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let failed_in = failed.clone();
    gpui_platform::application()
        .with_assets(super::icons::Assets)
        .run(move |cx: &mut App| {
            let window = open_window(cx, sample_opened());
            cx.spawn(async move |cx| {
                let shot = match window.await {
                    Ok(handle) => shoot_all(handle, &dir, cx).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = shot {
                    *failed_in.borrow_mut() = Some(e);
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    match failed.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

async fn shoot_all(
    handle: WindowHandle<Settings>,
    dir: &Path,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    for (pass, appearance, min) in PASSES {
        let pass_dir = dir.join(pass);
        std::fs::create_dir_all(&pass_dir)?;
        let (w, h) = if min {
            (WINDOW_MIN_W, WINDOW_MIN_H)
        } else {
            (WINDOW_W, WINDOW_H)
        };
        handle.update(cx, |settings, window, _| {
            settings.appearance = Some(appearance);
            window.resize(size(px(w), px(h)));
        })?;
        for (n, shot) in shots().iter().enumerate() {
            handle.update(cx, |settings, _, cx| {
                let mut form = sample_form();
                (shot.set)(&mut form);
                super::download::lock(&settings.download).model_present = shot.state != NO_MODEL;
                settings.replace_form(form, cx);
                settings.go_to(shot.pane, cx);
            })?;
            cx.background_executor().timer(SETTLE).await;
            let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
            let image = capture::client_area(hwnd)?;
            image.save(pass_dir.join(file_name(n, shot)))?;
        }
    }
    // Back to the form as opened, so the window closes with nothing to ask
    // about.
    handle.update(cx, |settings, window, cx| {
        settings.replace_form(sample_form(), cx);
        window.remove_window();
    })?;
    Ok(())
}

fn hwnd(window: &gpui::Window) -> anyhow::Result<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window)?.as_raw() {
        RawWindowHandle::Win32(h) => Ok(h.hwnd.get()),
        other => anyhow::bail!("not a Win32 window: {other:?}"),
    }
}

mod capture {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    /// `PW_CLIENTONLY | PW_RENDERFULLCONTENT`: the client area, as the
    /// compositor has it — GPUI draws through DirectComposition, which a
    /// plain `PrintWindow` comes back blank for.
    const FLAGS: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(0x1 | 0x2);

    pub fn client_area(hwnd: isize) -> anyhow::Result<image::RgbaImage> {
        let hwnd = HWND(hwnd as *mut _);
        let mut rect = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rect)? };
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        anyhow::ensure!(w > 0 && h > 0, "the window has no client area");

        let mut bgra = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bitmap);
            let printed = PrintWindow(hwnd, mem, FLAGS).as_bool();
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    // Negative: rows top-down, as an image has them.
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let rows = GetDIBits(
                mem,
                bitmap,
                0,
                h as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            anyhow::ensure!(printed, "PrintWindow failed");
            anyhow::ensure!(rows == h, "GetDIBits read {rows} of {h} rows");
        }
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }
        image::RgbaImage::from_raw(w as u32, h as u32, bgra)
            .ok_or_else(|| anyhow::anyhow!("the capture is the wrong size"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pane_is_shot_and_each_state_follows_its_page() {
        let shots = shots();
        for pane in Pane::ALL {
            assert!(shots.iter().any(|s| s.pane == pane && s.state.is_empty()));
        }
        for state in STATES {
            let at = shots.iter().position(|s| s.state == state.state).unwrap();
            let plain = shots
                .iter()
                .position(|s| s.pane == state.pane && s.state.is_empty())
                .unwrap();
            assert!(plain < at, "{} comes before its pane", state.state);
        }
        assert_eq!(file_name(0, &shots[0]), "01-recording.png");
    }
}
