// Single-instance gate using a Windows named mutex.
//
// Returns Ok(Some(guard)) if we are the first instance in this logon session —
// the guard owns the mutex handle and releases it on drop. Returns Ok(None) if
// another instance already holds it.
//
// `Local\`, not `Global\`: config, history, keys and the tray are all per
// user, so a second user on the same machine (fast user switching, RDP) runs
// their own Draft rather than being turned away by someone else's.

use anyhow::Result;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

pub struct InstanceGuard {
    handle: HANDLE,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn acquire() -> Result<Option<InstanceGuard>> {
    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\Draft.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return Ok(None);
        }
        Ok(Some(InstanceGuard { handle }))
    }
}
