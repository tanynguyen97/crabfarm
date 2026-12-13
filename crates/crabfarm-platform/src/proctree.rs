//! Ownership of the process tree of one rustc job (CF-9).
//!
//! `Child::kill` only ends rustc. rustc starts helpers of its own (the linker
//! for a proc-macro dylib, `cc`), and on Windows a surviving grandchild keeps
//! its files open, so the sandbox cannot be deleted and the plaintext sources
//! stay on disk. The process is therefore placed under a handle that reaches
//! the whole tree:
//!
//! - Windows: a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Closing
//!   the handle (also when the node itself dies) or `kill` ends every member.
//! - Unix: its own process group, killed as a group.
//!
//! Only the process this node spawned, and what that process started, is ever
//! touched.

use std::process::Command;

#[cfg(test)]
mod tests;

/// Keep a console child from opening a window when the node has no console
/// (`crabfarmd` on Windows). Harmless when it has one: output is piped anyway.
pub fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Prepare `cmd` so its process can be tracked as a tree. Call before spawning.
pub fn configure(cmd: &mut Command) {
    no_window(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // pgid == pid of the child: a group of its own.
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessId, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    pub struct Tree(HANDLE);

    // A job handle is usable from any thread.
    unsafe impl Send for Tree {}
    unsafe impl Sync for Tree {}

    impl Tree {
        /// Create a kill-on-close job and put `process` into it.
        pub fn adopt(process: *mut c_void) -> anyhow::Result<Tree> {
            // SAFETY: plain Win32 calls with valid arguments; the handle is
            // owned by `Tree` from here on and closed exactly once in `drop`.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    anyhow::bail!(
                        "CreateJobObject failed: {}",
                        std::io::Error::last_os_error()
                    );
                }
                let tree = Tree(job);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    anyhow::bail!(
                        "SetInformationJobObject failed: {}",
                        std::io::Error::last_os_error()
                    );
                }
                if AssignProcessToJobObject(job, process) == 0 {
                    anyhow::bail!(
                        "AssignProcessToJobObject failed: {}",
                        std::io::Error::last_os_error()
                    );
                }
                resume_primary_thread(process)?;
                Ok(tree)
            }
        }

        pub fn kill(&self) {
            // SAFETY: the handle is valid until `drop`.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        pub fn accounting(&self) -> std::io::Result<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION> {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: the live job handle is owned by this Tree. `info` has
            // the documented layout/size for this query and outlives it.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(info)
            }
        }

        pub fn finished(&mut self) {}
    }

    // std/tokio retain the process handle, not CreateProcess's primary thread
    // handle. The suspended child has not run user code or spawned helpers;
    // find only its thread and resume it after kill-on-close ownership exists.
    fn resume_primary_thread(process: HANDLE) -> anyhow::Result<()> {
        // SAFETY: all queried handles are owned here and closed on every path.
        unsafe {
            let pid = GetProcessId(process);
            anyhow::ensure!(
                pid != 0,
                "GetProcessId failed: {}",
                std::io::Error::last_os_error()
            );
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            anyhow::ensure!(
                snapshot != INVALID_HANDLE_VALUE,
                "thread snapshot failed: {}",
                std::io::Error::last_os_error()
            );
            let result = (|| {
                let mut entry: THREADENTRY32 = std::mem::zeroed();
                entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
                let mut found = Thread32First(snapshot, &mut entry);
                while found != 0 {
                    if entry.th32OwnerProcessID == pid {
                        let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                        anyhow::ensure!(
                            !thread.is_null(),
                            "OpenThread failed: {}",
                            std::io::Error::last_os_error()
                        );
                        let resumed = ResumeThread(thread);
                        let error = std::io::Error::last_os_error();
                        CloseHandle(thread);
                        anyhow::ensure!(resumed != u32::MAX, "ResumeThread failed: {error}");
                        return Ok(());
                    }
                    found = Thread32Next(snapshot, &mut entry);
                }
                anyhow::bail!("suspended child has no primary thread")
            })();
            CloseHandle(snapshot);
            result
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // KILL_ON_JOB_CLOSE ends whatever is still in the job.
            // SAFETY: closes the handle this value owns.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    pub struct Tree {
        pgid: i32,
        armed: bool,
    }

    impl Tree {
        pub fn adopt(pid: u32) -> anyhow::Result<Tree> {
            let pgid = i32::try_from(pid)
                .ok()
                .filter(|p| *p > 1)
                .ok_or_else(|| anyhow::anyhow!("invalid child pid"))?;
            Ok(Tree { pgid, armed: true })
        }

        pub fn kill(&self) {
            // SAFETY: signals the process group this node created for its
            // own child (`process_group(0)`); the leader has not been reaped
            // while the tree is armed, so the group id cannot be reused.
            unsafe {
                libc::kill(-self.pgid, libc::SIGKILL);
            }
        }

        /// The child was reaped after a normal exit: its group id may be
        /// reused from now on, so the group is no longer signalled.
        pub fn finished(&mut self) {
            self.armed = false;
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            if self.armed {
                self.kill();
            }
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub struct Tree;
    impl Tree {
        pub fn adopt(_: u32) -> anyhow::Result<Tree> {
            anyhow::bail!("process trees are not supported on this platform")
        }
        pub fn kill(&self) {}
        pub fn finished(&mut self) {}
    }
}

/// The tracked process tree of one job. Dropping it ends the tree (Windows:
/// always; Unix: unless `finished` was called).
pub struct ProcessTree(imp::Tree);

impl ProcessTree {
    /// Track a synchronous CLI child prepared with [`configure`] with the same
    /// ownership guarantees. On Windows adoption also resumes the child.
    pub fn adopt_std(child: &std::process::Child) -> anyhow::Result<ProcessTree> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            Ok(ProcessTree(imp::Tree::adopt(child.as_raw_handle())?))
        }
        #[cfg(not(windows))]
        {
            Ok(ProcessTree(imp::Tree::adopt(child.id())?))
        }
    }
    /// Track the tree of a freshly spawned `child` (spawned from a command that
    /// went through [`configure`]). Windows children start suspended and are
    /// resumed only after assignment to the kill-on-close job.
    pub fn adopt(child: &tokio::process::Child) -> anyhow::Result<ProcessTree> {
        #[cfg(windows)]
        {
            let handle = child
                .raw_handle()
                .ok_or_else(|| anyhow::anyhow!("child already exited"))?;
            Ok(ProcessTree(imp::Tree::adopt(handle)?))
        }
        #[cfg(not(windows))]
        {
            let pid = child
                .id()
                .ok_or_else(|| anyhow::anyhow!("child already exited"))?;
            Ok(ProcessTree(imp::Tree::adopt(pid)?))
        }
    }

    /// End every process of the tree now.
    pub fn kill(&self) {
        self.0.kill();
    }

    /// Job termination is asynchronous. Check this build's kernel job object
    /// before cleaning its workspace, even if the root has already exited.
    #[cfg(windows)]
    pub fn is_empty(&self) -> std::io::Result<bool> {
        Ok(self.0.accounting()?.ActiveProcesses == 0)
    }

    /// All processes ever assigned to this job, including its root and
    /// short-lived descendants that exited before this query.
    #[cfg(windows)]
    pub fn total_processes(&self) -> anyhow::Result<u32> {
        Ok(self.0.accounting()?.TotalProcesses)
    }

    /// The root process exited normally and was reaped.
    pub fn finished(&mut self) {
        self.0.finished();
    }
}
