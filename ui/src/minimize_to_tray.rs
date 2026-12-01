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

pub fn install(window: &impl HasWindowHandle) {
    let Ok(window) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(handle) = window.as_raw() {
        // SAFETY: the UI calls this on the window's owning thread with a live HWND.
        // The subclass holds no borrowed state. If installation fails, minimize stays native.
        unsafe { SetWindowSubclass(handle.hwnd.get() as HWND, Some(window_proc), SUBCLASS_ID, 0) };
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // Handle the system command before the window becomes minimized and may stop drawing.
    // Post a close request to reuse the existing close-to-tray path without reentrancy.
    // SAFETY: Windows invokes this callback on the owning thread with this subclass's HWND.
    unsafe {
        if msg == WM_SYSCOMMAND
            && (wparam & 0xfff0) == SC_MINIMIZE as usize
            && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
        {
            return 0;
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(window_proc), id);
        }
        let result = DefSubclassProc(hwnd, msg, wparam, lparam);
        // GPUI's caption button minimizes directly, bypassing WM_SYSCOMMAND.
        // Let GPUI record the minimized state before requesting its close-to-tray path.
        if msg == WM_SIZE && wparam == SIZE_MINIMIZED as usize {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, SIZE_MAXIMIZED,
        SIZE_MINIMIZED, SIZE_RESTORED, SendMessageW, WM_SIZE, WS_POPUP,
    };

    struct TestWindow(HWND);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: the test owns this hidden window on the current thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn direct_minimize_requests_close_to_tray() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: the built-in class and all pointers remain valid for this call.
        let window = TestWindow(unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        });
        assert!(!window.0.is_null());
        // SAFETY: this thread owns the window; no borrowed state is installed.
        unsafe {
            assert_ne!(
                SetWindowSubclass(window.0, Some(window_proc), SUBCLASS_ID, 0),
                0
            );
            let mut message: MSG = std::mem::zeroed();
            for size in [SIZE_RESTORED, SIZE_MAXIMIZED] {
                SendMessageW(window.0, WM_SIZE, size as usize, 0);
                assert_eq!(
                    PeekMessageW(&mut message, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE),
                    0
                );
            }
            // GPUI's caption button calls ShowWindowAsync instead of sending SC_MINIMIZE.
            SendMessageW(window.0, WM_SIZE, SIZE_MINIMIZED as usize, 0);
            assert_ne!(
                PeekMessageW(&mut message, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE),
                0,
                "direct minimize bypassed close-to-tray"
            );
            SendMessageW(window.0, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
            assert_ne!(
                PeekMessageW(&mut message, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE),
                0
            );
        }
    }
}
