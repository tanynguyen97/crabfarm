use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            PostMessageW, SC_MINIMIZE, SIZE_MINIMIZED, WM_CLOSE, WM_NCDESTROY, WM_SIZE,
            WM_SYSCOMMAND,
        },
    },
};

const SUBCLASS_ID: usize = 1;

pub fn install(window: &(impl HasWindowHandle + ?Sized), enabled: bool) {
    let Ok(window) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(handle) = window.as_raw() {
        // SAFETY: the UI calls this on the window's owning thread with a live HWND.
        // The subclass holds no borrowed state. If installation fails, minimize stays native.
        unsafe {
            SetWindowSubclass(
                handle.hwnd.get() as HWND,
                Some(window_proc),
                SUBCLASS_ID,
                usize::from(enabled),
            )
        };
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    enabled: usize,
) -> LRESULT {
    // Handle the system command before the window becomes minimized and may stop drawing.
    // Post a close request to reuse the existing close-to-tray path without reentrancy.
    // SAFETY: Windows invokes this callback on the owning thread with this subclass's HWND.
    unsafe {
        if enabled != 0
            && msg == WM_SYSCOMMAND
            && (wparam & 0xfff0) == SC_MINIMIZE as usize
            && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
        {
            return 0;
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(window_proc), id);
        }
        let result = DefSubclassProc(hwnd, msg, wparam, lparam);
        // Direct native minimize calls can bypass WM_SYSCOMMAND.
        // Let the window runtime record minimization before requesting close-to-tray.
        if enabled != 0 && msg == WM_SIZE && wparam == SIZE_MINIMIZED as usize {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        result
    }
}

#[cfg(test)]
mod tests;
