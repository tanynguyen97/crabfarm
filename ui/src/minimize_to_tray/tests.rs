use super::*;
use std::ptr;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, SIZE_MAXIMIZED, SIZE_MINIMIZED,
    SIZE_RESTORED, SendMessageW, WM_SIZE, WS_POPUP,
};

struct TestWindow(HWND);

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: the test owns this hidden window on the current thread.
        unsafe { DestroyWindow(self.0) };
    }
}

fn test_window() -> TestWindow {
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
    window
}

#[test]
fn direct_minimize_requests_close_to_tray() {
    let window = test_window();
    // SAFETY: this thread owns the window; no borrowed state is installed.
    unsafe {
        assert_ne!(
            SetWindowSubclass(window.0, Some(window_proc), SUBCLASS_ID, 1),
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
        // Direct native minimize calls may not send SC_MINIMIZE.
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

#[test]
fn disabled_minimize_to_tray_keeps_native_minimization() {
    let window = test_window();
    // SAFETY: this thread owns the hidden window and the subclass has no borrowed state.
    unsafe {
        assert_ne!(
            SetWindowSubclass(window.0, Some(window_proc), SUBCLASS_ID, 0),
            0
        );
        let mut message: MSG = std::mem::zeroed();
        SendMessageW(window.0, WM_SIZE, SIZE_MINIMIZED as usize, 0);
        assert_eq!(
            PeekMessageW(&mut message, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE),
            0,
            "disabled minimize-to-tray must not post a close request"
        );
        SendMessageW(window.0, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
        assert_eq!(
            PeekMessageW(&mut message, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE),
            0
        );
    }
}
