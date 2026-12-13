//! Files in the data directory that other users of the machine must not read:
//! keys, the IPC token, invite hashes (DESIGN section 3).
//!
//! The restriction is part of the creation, never applied afterwards (CF-25):
//! Unix creates the file with mode 0600; Windows creates it with `CreateFileW`
//! and a security descriptor that carries an explicit, protected DACL granting
//! only the current user (inheritance is cut). So there is no moment at which a
//! secret, or even an empty file that will hold one, is open to other users, and
//! the DACL travels with the file through the rename.

use anyhow::Context;
use std::fs::File;
use std::path::Path;

/// Write `data` to `path` readable by the current user only. The content goes
/// to a temporary file first, so a crash never leaves a truncated key under the
/// real name and a reader never sees a half-written token.
pub fn write_private(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut tmp_name = path.file_name().context("file name")?.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    // A leftover from a crashed run may carry any permissions (or be a link):
    // it is removed, and the file below is created fresh and exclusively, so the
    // mode and the DACL always come from this call.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("remove stale {}", tmp.display())),
    }
    let mut f = create_new_private(&tmp).with_context(|| format!("create {}", tmp.display()))?;
    if let Err(e) = f.write_all(data) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {}", tmp.display()));
    }
    f.sync_all().ok();
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

/// Create `path` (which must not exist) for writing, readable by the current
/// user only from the first instant.
#[cfg(unix)]
pub fn create_new_private(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Create `path` (which must not exist) for writing, with a protected DACL that
/// has exactly one entry, full access for the current user.
#[cfg(windows)]
pub fn create_new_private(path: &Path) -> std::io::Result<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL};
    private_create(path, false, |wide, sa| unsafe {
        let handle = CreateFileW(
            wide,
            GENERIC_WRITE,
            0,
            sa,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    })
}

/// Create a directory whose descendants inherit access only for this account.
#[cfg(windows)]
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    private_create(path, true, |wide, sa| unsafe {
        if windows_sys::Win32::Storage::FileSystem::CreateDirectoryW(wide, sa) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })
}

#[cfg(unix)]
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(windows)]
fn private_create<T>(
    path: &Path,
    inherit: bool,
    create: impl FnOnce(
        *const u16,
        *const windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
    ) -> std::io::Result<T>,
) -> std::io::Result<T> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        InitializeSecurityDescriptor, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    };

    // The DACL lives in this buffer until `CreateFileW` has returned.
    let mut acl_buf = current_user_acl(inherit)?;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: plain Win32 calls on memory owned by this function. The security
    // descriptor and the ACL it points to outlive `CreateFileW`, which copies
    // what it needs; the handle returned is owned by the `File` made from it.
    unsafe {
        let mut sd: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let psd = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
        // SECURITY_DESCRIPTOR_REVISION is 1.
        if InitializeSecurityDescriptor(psd, 1) == 0
            || SetSecurityDescriptorDacl(psd, 1, acl_buf.as_mut_ptr().cast(), 0) == 0
            || SetSecurityDescriptorControl(psd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: psd,
            bInheritHandle: 0,
        };
        create(wide.as_ptr(), &sa)
    }
}

/// An ACL (in a `u32` buffer, so it is aligned) with exactly one entry: full
/// access for the user of the current process.
#[cfg(windows)]
fn current_user_acl(inherit: bool) -> std::io::Result<Vec<u32>> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAceEx, CONTAINER_INHERIT_ACE,
        GetLengthSid, GetTokenInformation, InitializeAcl, OBJECT_INHERIT_ACE, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let last = std::io::Error::last_os_error;
    // SAFETY: plain Win32 calls. Every buffer below is owned by this function,
    // sized by the API itself (`GetTokenInformation`, `GetLengthSid`), and
    // outlives the calls that read it; the token handle is closed on every path.
    // The ACL gets a copy of the SID, so the token buffer is not needed after.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(last());
        }
        let result = (|| {
            let mut len = 0u32;
            // The first call only reports the size.
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            if len == 0 {
                return Err(last());
            }
            // u64 elements keep the buffer aligned for TOKEN_USER.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
                return Err(last());
            }
            let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
            let sid_len = GetLengthSid(sid) as usize;
            // ACL header, one ACE (its SidStart member overlaps the SID), DWORD aligned.
            let acl_size = (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>()
                + sid_len)
                .next_multiple_of(4);
            let mut acl_buf = vec![0u32; acl_size / 4];
            let acl = acl_buf.as_mut_ptr().cast::<ACL>();
            if InitializeAcl(acl, acl_size as u32, ACL_REVISION) == 0 {
                return Err(last());
            }
            let flags = if inherit {
                CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE
            } else {
                0
            };
            if AddAccessAllowedAceEx(acl, ACL_REVISION, flags, FILE_ALL_ACCESS, sid) == 0 {
                return Err(last());
            }
            Ok(acl_buf)
        })();
        CloseHandle(token);
        result
    }
}

#[cfg(test)]
mod tests;

/// Open a regular input or directory without following reparse points or permitting replacement.
#[cfg(windows)]
pub fn open_plain(
    path: &Path,
    directory: bool,
    reject_hard_links: bool,
) -> anyhow::Result<std::fs::File> {
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetFileInformationByHandle,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.file_attributes() & 0x400 == 0 && meta.is_dir() == directory,
        "aliased or unexpected workspace input"
    );
    if !directory && reject_hard_links {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the live handle; info has the Win32 layout.
        anyhow::ensure!(
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                && info.nNumberOfLinks == 1,
            "hard-linked or unreadable workspace input"
        );
    }
    Ok(file)
}
