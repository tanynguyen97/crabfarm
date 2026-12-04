//! Windows app appearance, independent of iced's current window palette.
use windows_sys::{
    Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    core::w,
};

pub(super) fn is_dark() -> bool {
    let mut light: u32 = 1;
    let mut size = std::mem::size_of_val(&light) as u32;
    // SAFETY: the strings are NUL-terminated and the DWORD buffer has the supplied size.
    // RegGetValueW opens and closes the subkey; no handle is retained.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    // Missing or unreadable preferences use the default light appearance.
    result == 0 && light == 0
}
