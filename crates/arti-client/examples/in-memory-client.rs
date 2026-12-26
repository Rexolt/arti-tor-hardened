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

//! Connect to an address over Tor, without storing anything on disk.
//!
//! ```text
//! cargo run --release -p arti-client --example in-memory-client -- example.com 80
//! ```
//!
//! To connect to an onion service, add `--features onion-service-client`.
//! This does not work with the `pt-client` feature:
//! pluggable transports need a directory of their own.
//!
//! This is also a manual acceptance test for `storage.in_memory`:
//! run it under `strace` to see that it does not create, write, rename or remove any files.
//!
//! ```text
//! strace -f -e trace=%file,write -o trace.txt target/release/examples/in-memory-client
//! ```
//!
//! Add a third argument, `disk`, to use temporary directories instead, for comparison.

use anyhow::Context as _;
use arti_client::TorClient;
use arti_client::config::{CfgPath, TorClientConfigBuilder};
use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_crate as tokio;
use web_time_compat::{Instant, InstantExt as _};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "example.com".into());
    let port: u16 = match args.next() {
        Some(port) => port.parse().context("invalid port")?,
        None => 80,
    };
    let on_disk = args.next().as_deref() == Some("disk");

    // Only used with `disk`. (This doesn't create anything on its own.)
    let mut temp_dir = None;

    let mut builder = if on_disk {
        let dir = temp_dir.insert(tempfile::tempdir()?).path();
        TorClientConfigBuilder::from_directories(dir.join("state"), dir.join("cache"))
    } else {
        let mut builder = TorClientConfigBuilder::in_memory();
        // There is no need to set these, since they are ignored.
        // We do it so that you can tell if anything tries to use them after all.
        builder
            .storage()
            .state_dir(CfgPath::new_literal("/nonexistent/arti-state"))
            .cache_dir(CfgPath::new_literal("/nonexistent/arti-cache"));
        builder
    };

    // The native keystore, which is on by default if it is compiled in, is on disk.
    #[cfg(feature = "keymgr")]
    {
        use arti_client::config::BoolOrAuto;
        let keystore = builder.storage().keystore();
        keystore.enabled(BoolOrAuto::Explicit(false));
    }
    let config = builder.build()?;

    let start = Instant::get();
    let tor = TorClient::create_bootstrapped(config).await?;
    eprintln!("bootstrapped in {:.1?}", start.elapsed());

    let stream = tor.connect((host.as_str(), port)).await;
    // Don't keep the address of an onion service around.
    #[cfg(feature = "onion-service-client")]
    tor.forget_all_hs_client_state()?;
    let mut stream = stream.context("connect")?;
    eprintln!("connected after {:.1?}", start.elapsed());

    let request = format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    // The stream might buffer our request until we flush it.
    stream.flush().await?;

    let mut response = Vec::new();
    stream.read_to_end(&mut response).await?;
    println!("{}", String::from_utf8_lossy(&response));

    Ok(())
}
