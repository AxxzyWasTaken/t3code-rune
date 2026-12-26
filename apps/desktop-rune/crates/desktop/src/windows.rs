//! Windows startup, before the window and the bundled server are created.

use windows_sys::Win32::Foundation::{CloseHandle, RECT};
use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONINFORMATION, MessageBoxW, SPI_GETWORKAREA, SystemParametersInfoW,
};
use windows_sys::core::w;

/// The installer holds this only while the files are changing, never on the Finish page.
pub(super) fn check_install() {
    // SAFETY: the strings are static and null-terminated. OpenMutex returns a handle we own.
    unsafe {
        let handle = OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            0,
            w!("Local\\io.github.vkpdeveloper.t3coderune.installing"),
        );
        if handle.is_null() {
            return;
        }
        CloseHandle(handle);
        MessageBoxW(
            std::ptr::null_mut(),
            w!("T3 Code Rune is updating. Please wait for setup to finish."),
            w!("T3 Code Rune"),
            MB_ICONINFORMATION,
        );
    }
    std::process::exit(0);
}

/// Leave space for the window frame inside the primary display's work area.
pub(super) fn work_size() -> Option<(f32, f32)> {
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT into the supplied buffer.
    unsafe {
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut rect).cast(), 0) == 0 {
            return None;
        }
        let scale = GetDpiForSystem() as f32 / 96.0;
        let room = |pixels| (pixels as f32 / scale - 32.0).max(1.0);
        Some((room(rect.right - rect.left), room(rect.bottom - rect.top)))
    }
}

/// The setup program may still have its own executable open when it relaunches us.
pub(super) fn clear_download() {
    let path = t3_prefs::state_dir().join("rune-updates/update.exe");
    let _ = rune::task::spawn("remove-update", move || {
        for _ in 0..20 {
            match std::fs::remove_file(&path) {
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                _ => break,
            }
        }
    });
}
