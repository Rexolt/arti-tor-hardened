// @@ begin example lint list maintained by maint/add_warning @@
#![allow(unknown_lints)] // @@REMOVE_WHEN(ci_arti_nightly)
#![allow(clippy::bool_assert_comparison)]
#![allow(clippy::clone_on_copy)]
#![allow(clippy::dbg_macro)]
#![allow(clippy::mixed_attributes_style)]
#![allow(clippy::print_stderr)]
#![allow(clippy::print_stdout)]
#![allow(clippy::single_char_pattern)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::unchecked_time_subtraction)]
#![allow(clippy::useless_vec)]
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::string_slice)] // See arti#2571
//! <!-- @@ end example lint list maintained by maint/add_warning @@ -->

//! Connect to an onion service, then forget it, and wait for a memory dump.
//!
//! This is a manual acceptance test for
//! [`TorClient::forget_all_hs_client_state`](arti_client::TorClient::forget_all_hs_client_state):
//! after it, the `.onion` address should not be recoverable from this process's memory,
//! even though the stream to the service is still open.
//!
//! The address is read from a file, not taken from the command line:
//! `argv` (and the environment) stay in process memory until exit.
//!
//! ```text
//! printf '%s' 'xxxxxxxx...xxxx.onion' > addr.txt
//! cargo run --release -p arti-client --features onion-service-client \
//!     --example onion-forget -- addr.txt 80
//! # When it says "ready", in another terminal:
//! gcore -o dump <PID>
//! grep -a -i -c '<the base32 label, without .onion>' dump.<PID>   # expect 0
//! ```
//!
//! Add a third argument, `keep`, to skip the forget step, for comparison:
//! then the address is expected to be found.
//!
//! No `tracing` subscriber is installed, so Arti's log messages are never formatted.
//!
//! It uses [`arti_hardening::ZeroizingAllocator`], as a hardened application should,
//! so that freed memory does not keep copies either.
//! It does *not* call `arti_hardening::harden_process`, which a real application
//! should do: that would stop `gcore` (as the same user) from taking the dump.

#[cfg(feature = "onion-service-client")]
use tokio_crate as tokio;

#[cfg(feature = "onion-service-client")]
#[global_allocator]
static GLOBAL: arti_hardening::ZeroizingAllocator = arti_hardening::ZeroizingAllocator::new();

#[cfg(feature = "onion-service-client")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use anyhow::Context as _;
    use arti_client::TorClient;
    use arti_client::config::TorClientConfigBuilder;
    use std::io::Read as _;
    use zeroize::Zeroizing;

    let mut args = std::env::args().skip(1);
    let usage = "usage: onion-forget <file containing the .onion address> <port> [keep]";
    let addr_file = args.next().context(usage)?;
    let port: u16 = args.next().context(usage)?.parse().context(usage)?;
    let keep = args.next().as_deref() == Some("keep");

    // Read the address into a buffer that is never reallocated, and is wiped when dropped.
    let mut buf = Zeroizing::new(vec![0_u8; 256]);
    let mut len = 0;
    let mut file = std::fs::File::open(&addr_file).context("open address file")?;
    loop {
        let n = file.read(&mut buf[len..]).context("read address file")?;
        len += n;
        if n == 0 || len == buf.len() {
            break;
        }
    }
    let onion = std::str::from_utf8(&buf[..len])
        .context("address file is not UTF-8")?
        .trim();

    // Keep the state directory out of the way; we don't want to persist anything.
    let state_dir = tempfile::tempdir()?;
    let cache_dir = tempfile::tempdir()?;
    let config =
        TorClientConfigBuilder::from_directories(state_dir.path(), cache_dir.path()).build()?;

    eprintln!("bootstrapping...");
    let tor = TorClient::create_bootstrapped(config).await?;

    eprintln!("connecting...");
    let stream = tor.connect((onion, port)).await;
    drop(buf);

    if keep {
        eprintln!("NOT forgetting onion service state (`keep`)");
    } else {
        // Do this whether or not the connection succeeded.
        tor.forget_all_hs_client_state()?;
        eprintln!("forgot onion service state");
    }
    let stream = stream.context("connect")?;

    eprintln!(
        "ready: connected, stream still open. PID {}. Take a memory dump now; press Enter to exit.",
        std::process::id()
    );
    // Wait in a thread, so as not to block the runtime that drives the stream.
    tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new())).await??;

    drop(stream);
    Ok(())
}

#[cfg(not(feature = "onion-service-client"))]
pub fn main() {
    panic!("this example can only run with feature `onion-service-client` enabled");
}
