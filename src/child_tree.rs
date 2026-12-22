//! Stop only processes launched by this editor instance.
use std::process::{Child, Command};

pub(crate) fn isolate(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}

// Only signal descendants of the command we launched. Avoid shells and
// executable-name based termination (other workspaces may be testing too).
#[cfg(unix)]
pub(crate) struct Tree;
#[cfg(unix)]
impl Tree {
    pub(crate) fn new(_: &Child) -> Self {
        Self
    }
    pub(crate) fn stop(&self, child: &mut Child) {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        if let Ok(pid) = i32::try_from(child.id())
            && pid > 1
        {
            // SAFETY: process_group(0) made this unreaped child the leader.
            // A negative PID addresses its group, never the editor's group.
            unsafe {
                let _ = kill(-pid, 9);
            }
        }
        let _ = child.kill();
    }
}
#[cfg(windows)]
pub(crate) struct Tree(*mut std::ffi::c_void);
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(
        attributes: *const std::ffi::c_void,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn TerminateJobObject(job: *mut std::ffi::c_void, exit_code: u32) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}
#[cfg(windows)]
impl Tree {
    pub(crate) fn new(child: &Child) -> Self {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: create a private unnamed job. The child owns a live process
        // handle for the assignment, and the job is owned solely by Tree.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() && AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
                CloseHandle(job);
                return Self(std::ptr::null_mut());
            }
            Self(job)
        }
    }
    pub(crate) fn stop(&self, child: &mut Child) {
        if !self.0.is_null() {
            // SAFETY: this is our private job with only our child process tree.
            unsafe {
                let _ = TerminateJobObject(self.0, 130);
            }
        }
        let _ = child.kill();
    }
}
#[cfg(windows)]
impl Drop for Tree {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this Tree owns the job handle and closes it once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

impl Tree {
    pub(crate) fn attached(&self) -> bool {
        #[cfg(windows)]
        {
            !self.0.is_null()
        }
        #[cfg(unix)]
        {
            true
        }
    }
}
