//! Check `harden_process` against what the kernel reports afterwards.
//!
//! Its own test binary, since it changes process-wide settings.

#![allow(clippy::unwrap_used)]

#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn harden_process_disables_dumps() {
    arti_hardening::harden_process().unwrap();

    // SAFETY: PR_GET_DUMPABLE takes no pointer arguments.
    let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
    assert_eq!(dumpable, 0, "process still dumpable");

    let mut rl = libc::rlimit {
        rlim_cur: 1,
        rlim_max: 1,
    };
    // SAFETY: `rl` is a valid, writable `rlimit`.
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut rl) }, 0);
    assert_eq!(
        (rl.rlim_cur, rl.rlim_max),
        (0, 0),
        "core dumps still allowed"
    );
}
