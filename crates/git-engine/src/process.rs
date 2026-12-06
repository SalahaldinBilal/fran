//! Git starts programs of its own (remote helpers, hooks), so stopping it means stopping the whole group.

use std::time::Duration;

use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::run::KeptProcess;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_SUSPENDED: u32 = 0x0000_0004;

pub fn prepare(command: &mut Command) {
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    command.process_group(0);
}

/// For a child that `Group::of` is given next: on Windows it only starts running once it's in the job object, so
/// nothing it starts can be outside it.
pub fn prepare_for_group(command: &mut Command) {
    prepare(command);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

/// Ends a git kept open on its input and waits until it's gone. Killing would only end Git for Windows' launcher, while
/// the real git it started goes on running in the folder until its input closes.
pub(crate) async fn end_kept(process: KeptProcess, mut stdin: Box<dyn AsyncWrite + Send + Unpin>) {
    let _ = stdin.shutdown().await;
    drop(stdin);
    match process {
        KeptProcess::Local(mut child) => {
            if tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
        }
        KeptProcess::Remote(mut process, exit) => {
            if tokio::time::timeout(Duration::from_secs(2), exit).await.is_ok() {
                process.finished();
            }
        }
    }
}

/// Stops everything the child started when dropped, unless it was told the child finished.
pub struct Group {
    finished: bool,
    inner: imp::Group,
}

impl Group {
    /// The child was prepared with `prepare_for_group`.
    pub fn of(child: &Child) -> std::io::Result<Self> {
        Ok(Self { finished: false, inner: imp::Group::of(child)? })
    }

    pub fn finished(&mut self) {
        self.finished = true;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.finished {
            self.inner.stop();
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use tokio::process::Child;
    use windows::Win32::Foundation::{HANDLE, NTSTATUS};
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};

    // Std can't hand out the main thread of a child yet, so the whole process is resumed.
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> NTSTATUS;
    }

    // No "kill on close" limit: a finished command may leave git's own background work (gc, fsmonitor) running.
    pub struct Group(OwnedHandle);

    impl Group {
        pub fn of(child: &Child) -> io::Result<Self> {
            let process = child.raw_handle().ok_or_else(|| io::Error::other("git has already stopped"))?;
            unsafe {
                let job = CreateJobObjectW(None, None)?;
                let job = OwnedHandle::from_raw_handle(job.0);
                AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process))?;
                let resumed = NtResumeProcess(HANDLE(process));
                if resumed.is_err() {
                    return Err(io::Error::other(format!("git couldn't be started (0x{:08X})", resumed.0)));
                }
                Ok(Self(job))
            }
        }

        pub fn stop(&self) {
            unsafe {
                let _ = TerminateJobObject(HANDLE(self.0.as_raw_handle()), 1);
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::time::Duration;

    use tokio::process::Child;

    pub struct Group(i32);

    impl Group {
        pub fn of(child: &Child) -> io::Result<Self> {
            let id = child.id().ok_or_else(|| io::Error::other("git has already stopped"))?;
            Ok(Self(id as i32))
        }

        /// SIGTERM first, so git can remove its lock files.
        pub fn stop(&self) {
            let group = self.0;
            unsafe {
                libc::kill(-group, libc::SIGTERM);
            }
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            });
        }
    }
}
