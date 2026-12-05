// The doorbell the Settings window rings after a Save, so the main process
// reloads `config.toml` then rather than when the window closes.
//
// A named Windows event, and nothing more: it carries no data. What changed is
// read from the config file and the keyring as before, so the Settings window
// still never talks to the main process (ADR 0002). Auto-reset, so one ring is
// one reload however long the main process takes to hear it.

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE};

use crate::wake::Waker;

const NAME: windows::core::PCWSTR = w!(r"Local\Draft.SettingsSaved");

fn open() -> windows::core::Result<HANDLE> {
    // Opens the event if the other side made it first.
    unsafe { CreateEventW(None, false, false, NAME) }
}

/// Settings side: tell the main process a Save landed. Without a main process
/// (the preview, a settings window run by hand) nobody hears it, which is fine.
pub fn ring() {
    match open() {
        Ok(event) => unsafe {
            if let Err(e) = SetEvent(event) {
                tracing::warn!(error = %e, "couldn't signal the save");
            }
            let _ = CloseHandle(event);
        },
        Err(e) => tracing::warn!(error = %e, "couldn't open the save signal"),
    }
}

/// Main side: a channel that receives after a ring (rings close together
/// arrive as one), and wakes the loop.
pub fn listen(waker: Waker) -> crossbeam_channel::Receiver<()> {
    let (tx, rx) = crossbeam_channel::unbounded();
    std::thread::spawn(move || {
        let event = match open() {
            Ok(e) => e,
            Err(e) => {
                tracing::error!(error = %e, "save signal unavailable; settings apply on close");
                return;
            }
        };
        while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
            if tx.send(()).is_err() {
                break;
            }
            waker.wake();
        }
    });
    rx
}
