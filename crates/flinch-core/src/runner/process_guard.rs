//! Cross-platform process-tree isolation for headless Blender runs.
//!
//! - Windows: assigns the child to a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
//! - Unix (macOS / Linux): spawns in its own process group (`process_group(0)`) and
//!   escalates `SIGTERM` -> grace period -> `SIGKILL` to the entire group (`-pgid`).

use std::io;
use std::time::Duration;
use tokio::process::{Child, Command};

/// Configure platform-specific process-group flags on a `tokio::process::Command`
/// before calling `.spawn()`.
pub fn configure_command_isolation(cmd: &mut Command) {
    cmd.kill_on_drop(true);

    #[cfg(unix)]
    {
        // Put Blender in its own process group so killpg(-pid, sig) reaps child workers too.
        cmd.process_group(0);
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
}

/// RAII handle that ensures the entire spawned process tree is terminated on
/// explicit cancellation, timeout, or drop.
pub struct ProcessTreeGuard {
    pid: Option<u32>,
    #[cfg(windows)]
    job_handle: Option<windows_sys::Win32::Foundation::HANDLE>,
}

// SAFETY: On Windows, a Job Object HANDLE is an opaque OS kernel handle that is
// safe to move across threads (only closed once in Drop).
#[cfg(windows)]
unsafe impl Send for ProcessTreeGuard {}
#[cfg(windows)]
unsafe impl Sync for ProcessTreeGuard {}

impl ProcessTreeGuard {
    /// Attach isolation to a freshly spawned `Child`.
    pub fn attach(child: &Child) -> io::Result<Self> {
        let pid = child.id();

        #[cfg(windows)]
        {
            let job_handle = if let Some(raw_handle) = child.raw_handle() {
                Some(create_and_assign_job(raw_handle as _)?)
            } else {
                None
            };
            Ok(Self { pid, job_handle })
        }

        #[cfg(not(windows))]
        {
            Ok(Self { pid })
        }
    }

    /// Gracefully terminate the process tree, then force-kill after `grace`.
    pub async fn terminate_tree(&mut self, child: &mut Child, grace: Duration) -> io::Result<()> {
        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                let pgid = -(pid as libc::pid_t);
                // Best-effort SIGTERM first so Blender can flush/close cleanly.
                let _ = unsafe { libc::kill(pgid, libc::SIGTERM) };

                match tokio::time::timeout(grace, child.wait()).await {
                    Ok(Ok(_)) => {
                        self.pid = None;
                        return Ok(());
                    }
                    _ => {
                        let _ = unsafe { libc::kill(pgid, libc::SIGKILL) };
                    }
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            self.pid = None;
            Ok(())
        }

        #[cfg(windows)]
        {
            let _ = grace;
            if let Some(job) = self.job_handle.take() {
                unsafe {
                    windows_sys::Win32::System::JobObjects::TerminateJobObject(job, 1);
                    windows_sys::Win32::Foundation::CloseHandle(job);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            self.pid = None;
            Ok(())
        }
    }

    /// Disarm the guard once the child has exited normally.
    pub fn disarm(&mut self) {
        self.pid = None;
        #[cfg(windows)]
        {
            if let Some(job) = self.job_handle.take() {
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(job);
                }
            }
        }
    }
}

impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            if let Some(pid) = self.pid.take() {
                let pgid = -(pid as libc::pid_t);
                let _ = unsafe { libc::kill(pgid, libc::SIGKILL) };
            }
        }

        #[cfg(windows)]
        {
            if let Some(job) = self.job_handle.take() {
                unsafe {
                    // Closing the handle with KILL_ON_JOB_CLOSE terminates all member processes.
                    windows_sys::Win32::Foundation::CloseHandle(job);
                }
            }
        }
    }
}

#[cfg(windows)]
fn create_and_assign_job(
    process_handle: windows_sys::Win32::Foundation::HANDLE,
) -> io::Result<windows_sys::Win32::Foundation::HANDLE> {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(null_mut(), null_mut());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let ok_info = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok_info == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(job);
            return Err(err);
        }

        let ok_assign = AssignProcessToJobObject(job, process_handle);
        if ok_assign == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(job);
            return Err(err);
        }

        Ok(job)
    }
}
