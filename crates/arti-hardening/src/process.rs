//! Process-wide settings against memory dumps.

use std::io;

/// Make it harder to obtain a dump of this process's memory.
///
/// * On Linux and Android: marks the process as not dumpable
///   (`prctl(PR_SET_DUMPABLE, 0)`), and sets the core dump size limit to zero.
///   Other processes of the same user can then no longer attach a debugger,
///   or read `/proc/<pid>/mem`.
/// * On other Unix systems: sets the core dump size limit to zero.
/// * Elsewhere: does nothing, and returns an error of kind
///   [`Unsupported`](io::ErrorKind::Unsupported).
///
/// None of this stops root (or a holder of `CAP_SYS_PTRACE`).
///
/// Call it early in `main`, before handling anything sensitive.
pub fn harden_process() -> io::Result<()> {
    imp::harden_process()
}

/// Unix implementation
#[cfg(unix)]
mod imp {
    use std::io;

    /// See [`super::harden_process`].
    pub(super) fn harden_process() -> io::Result<()> {
        let no_core = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `no_core` is a valid, initialised `rlimit` that outlives the call.
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &no_core) } != 0 {
            return Err(io::Error::last_os_error());
        }

        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let not_dumpable: libc::c_ulong = 0;
            // SAFETY: PR_SET_DUMPABLE takes one integer argument and no pointers.
            if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, not_dumpable, 0, 0, 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }

        Ok(())
    }
}

/// Implementation for platforms we have nothing for
#[cfg(not(unix))]
mod imp {
    use std::io;

    /// See [`super::harden_process`].
    pub(super) fn harden_process() -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process hardening is not implemented on this platform",
        ))
    }
}
