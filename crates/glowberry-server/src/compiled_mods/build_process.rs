use std::{
    fs::{File, TryLockError},
    io,
    os::unix::process::CommandExt,
    process::{Command, ExitStatus},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process_group};
use signal_hook_registry::SigId;

use super::Result;

const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) struct BuildProcess {
    cancelled: Arc<AtomicBool>,
    handlers: Vec<SigId>,
}

impl BuildProcess {
    pub fn new() -> io::Result<Self> {
        let mut process = Self {
            cancelled: Arc::default(),
            handlers: Vec::new(),
        };
        for signal in [Signal::TERM, Signal::INT, Signal::HUP] {
            let cancelled = Arc::clone(&process.cancelled);
            // The handler only stores to a lock-free flag.
            #[allow(unsafe_code)]
            let handler = unsafe {
                signal_hook_registry::register(signal.as_raw(), move || {
                    cancelled.store(true, Ordering::Relaxed);
                })?
            };
            process.handlers.push(handler);
        }
        Ok(process)
    }

    pub fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "mod build cancelled",
            ));
        }
        Ok(())
    }

    pub fn lock(&self, file: &File) -> io::Result<()> {
        loop {
            self.check()?;
            match file.try_lock() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => thread::sleep(POLL_INTERVAL),
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    pub fn run(&self, command: &mut Command) -> Result<ExitStatus> {
        self.check()?;
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            use rustix::process::{getpid, getppid, set_parent_process_death_signal};
            let parent = getpid();
            // Only async-signal-safe syscalls run here, between fork and exec.
            #[allow(unsafe_code)]
            unsafe {
                command.pre_exec(move || {
                    set_parent_process_death_signal(Some(Signal::KILL))?;
                    if getppid() != Some(parent) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn().map_err(|error| {
            format!(
                "starting {} for this mod build: {error}",
                command.get_program().to_string_lossy()
            )
        })?;
        loop {
            let status = self.check().and_then(|()| child.try_wait());
            match status {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(error) => {
                    let group = Pid::from_child(&child);
                    let _ = kill_process_group(group, Signal::KILL);
                    let _ = child.wait();
                    return Err(error.into());
                }
            }
        }
    }
}

impl Drop for BuildProcess {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            signal_hook_registry::unregister(handler);
        }
    }
}
