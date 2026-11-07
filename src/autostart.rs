// Per-user autostart via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
// No admin needed, no Task Scheduler quirks.
//
// Autostart is on only when the `Draft` value launches *this* exe. One left
// pointing at a path the exe has since moved from launches nothing at logon,
// so it reads as off, and turning autostart on rewrites it here. It is never
// rewritten unasked: a second copy of Draft (a dev build run from
// `target\debug`) would otherwise take the user's autostart over.

use anyhow::{anyhow, Context, Result};
use std::path::Path;
use windows::core::w;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: windows::core::PCWSTR = w!("Draft");

/// The command the Run value holds for `exe`: its path, quoted.
fn command_for(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// Whether the Run value `command` launches `exe`. Windows paths compare
/// without regard to case, and a hand-edited value may have lost its quotes.
fn launches(command: &str, exe: &Path) -> bool {
    let path = command.trim().trim_matches('"');
    path.eq_ignore_ascii_case(&exe.display().to_string())
}

pub fn is_enabled() -> bool {
    let Some(command) = run_value() else {
        return false;
    };
    match std::env::current_exe() {
        Ok(exe) if launches(&command, &exe) => true,
        Ok(exe) => {
            tracing::info!(
                registered = %command,
                current = %exe.display(),
                "autostart launches another exe; reading it as off"
            );
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, "current_exe failed; reading autostart as off");
            false
        }
    }
}

/// The `Draft` Run value, if there is one.
fn run_value() -> Option<String> {
    let mut size = 0u32;
    // SAFETY: a size query — no data buffer, `size` is a valid out-pointer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buf` holds `size` bytes, which is what the call is told.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn set_enabled(enable: bool) -> Result<()> {
    let exe = std::env::current_exe().context("current_exe")?;
    let quoted: Vec<u16> = command_for(&exe)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut hkey = HKEY::default();
        let open = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            0,
            KEY_READ | KEY_WRITE,
            &mut hkey,
        );
        if open != ERROR_SUCCESS {
            return Err(anyhow!("RegOpenKeyExW failed: {:?}", open));
        }

        let result = if enable {
            let bytes: &[u8] =
                std::slice::from_raw_parts(quoted.as_ptr() as *const u8, quoted.len() * 2);
            RegSetValueExW(hkey, VALUE, 0, REG_SZ, Some(bytes))
        } else {
            let r = RegDeleteValueW(hkey, VALUE);
            if r == ERROR_FILE_NOT_FOUND {
                ERROR_SUCCESS
            } else {
                r
            }
        };
        let _ = RegCloseKey(hkey);
        if result != ERROR_SUCCESS {
            return Err(anyhow!("registry write failed: {:?}", result));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\ada\Apps\Draft\draft.exe";

    #[test]
    fn the_value_written_for_an_exe_launches_it() {
        assert!(launches(&command_for(Path::new(EXE)), Path::new(EXE)));
    }

    #[test]
    fn a_value_left_behind_by_a_moved_exe_does_not_launch_this_one() {
        let old = command_for(Path::new(r"C:\Users\ada\Downloads\draft.exe"));
        assert!(!launches(&old, Path::new(EXE)));
    }

    #[test]
    fn the_same_path_in_another_case_or_without_quotes_still_launches_it() {
        assert!(launches(&EXE.to_uppercase(), Path::new(EXE)));
        assert!(launches(&format!("  {EXE} "), Path::new(EXE)));
    }
}
