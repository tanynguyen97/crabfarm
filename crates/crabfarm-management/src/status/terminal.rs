//! Alternate-screen and Windows console-mode lifetime.

use std::io::{IsTerminal, Write};

/// RAII terminal guard for alternate-screen ANSI rendering.
/// Restores cursor visibility, normal screen buffer, and Windows console mode on Drop.
pub(super) struct TerminalGuard {
    pub(super) ansi: bool,
    pub(super) color: bool,
    #[cfg(windows)]
    saved_mode: Option<(windows_sys::Win32::Foundation::HANDLE, u32)>,
}

impl TerminalGuard {
    pub(super) fn enter() -> Self {
        let is_tty = std::io::stdout().is_terminal();
        if !is_tty {
            return Self {
                ansi: false,
                color: false,
                #[cfg(windows)]
                saved_mode: None,
            };
        }
        #[cfg(not(windows))]
        if std::env::var_os("TERM").is_some_and(|v| v == "dumb") {
            return Self {
                ansi: false,
                color: false,
            };
        }
        #[cfg(windows)]
        let (ansi, saved_mode) = enable_windows_vt();
        #[cfg(not(windows))]
        let ansi = true;

        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let color = ansi && !no_color;
        if ansi {
            let mut out = std::io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l");
            let _ = out.flush();
        }
        Self {
            ansi,
            color,
            #[cfg(windows)]
            saved_mode,
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.ansi {
            let mut out = std::io::stdout();
            let _ = out.write_all(b"\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
        }
        #[cfg(windows)]
        if let Some((handle, mode)) = self.saved_mode {
            // SAFETY: `handle` is the valid stdout console handle returned by `GetStdHandle`
            // and `mode` is the exact console mode saved before enabling VT processing.
            unsafe {
                windows_sys::Win32::System::Console::SetConsoleMode(handle, mode);
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn enable_windows_vt() -> (bool, Option<(windows_sys::Win32::Foundation::HANDLE, u32)>) {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };
    // SAFETY: `GetStdHandle` and `GetConsoleMode`/`SetConsoleMode` are standard Win32 console
    // calls on the process stdout handle; we validate the handle before touching console mode.
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return (false, None);
        }
        let mut mode: u32 = 0;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return (false, None);
        }
        if mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0 {
            return (true, None);
        }
        if SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) == 0 {
            return (false, None);
        }
        (true, Some((handle, mode)))
    }
}
