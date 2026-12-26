[![Crates.io](https://img.shields.io/crates/v/arti.svg)](https://crates.io/crates/arti)

# Arti: reimplementing Tor in Rust

Arti is a project to produce an embeddable, production-quality implementation
of the [Tor](https://www.torproject.org/) anonymity protocols in the
[Rust](https://www.rust-lang.org/) programming language.

## About this fork: keeping `.onion` addresses out of memory

This repository is [upstream Arti](https://gitlab.torproject.org/tpo/core/arti)
(0.49.0) with a few changes on top. They let an application that uses
`arti-client` to connect to an onion service make sure that the service's
address cannot be recovered from a memory dump of the running process.

Upstream Arti keeps the identity (`HsId`) of every onion service it has
connected to in its onion service client cache, until 48 hours after it was
last used. A typical program keeps one `TorClient` for its whole run, so the
address stays in memory from the first connection until exit, whatever the
application does with its own copies.

The `arti-corpora` submodule (fuzzing corpora) points to a
[GitHub mirror](https://github.com/Rexolt/arti-corpora) of the
[upstream corpus repository](https://gitlab.torproject.org/tpo/core/arti-corpora),
so that GitHub can link it.

### What changed

* `tor-hscrypto`
  * `HsId`, `HsBlindId` and `Subcredential` implement `zeroize::Zeroize`.
    They are still `Copy`.
  * Formatting an `HsId` as a `.onion` name (redacted or not) works in a stack
    buffer that is wiped afterwards. Before, it built heap strings that were
    freed without being wiped. A test with a counting allocator checks that
    formatting does not allocate.
  * The temporary heap copies made by `HsId::from_str` are wiped.
* `tor-hsclient`
  * The client cache wipes each `HsId` in place when its entry is removed (by
    housekeeping or by `forget`) and when the cache is dropped. Entries are
    removed with `HashMap::retain` only: `HashMap::remove` moves the key out
    and leaves the original bytes in the table.
  * New `HsClientConnector::forget(&hsid)` and `forget_all()`: they drop the
    cached tunnel, descriptor and introduction point history of one service,
    or of all of them.
  * The circuit expiry task no longer keeps a copy of the `HsId`.
  * A connection attempt wipes its copies of the `HsId`, the blinded identity
    and the subcredential when it ends.
* `arti-client`
  * New `TorClient::forget_hs_client_state(&hsid)` and
    `TorClient::forget_all_hs_client_state()`, with the `onion-service-client`
    feature.
  * The `.onion` name inside a parsed `TorAddr` is held in a
    `Zeroizing<String>`, so it is wiped rather than just freed. As a side
    effect, the `Debug` output of such a `TorAddr` no longer shows the name.
    The same goes for the copy of the `HsId` kept while connecting.
  * `ErrorDetail::ObtainHsCircuit` keeps only a redacted name of the service
    (always redacted, whatever the safe logging setting), not its `HsId`.
  * The `onion-service-client` feature also enables `vanguards`. Upstream, a
    client built without that feature uses no vanguards for its onion service
    circuits, which makes guard discovery attacks easier. Now the default is
    "lite" vanguards; set `mode = "full"` in `[vanguards]` for stronger
    protection.
  * Without its `keymgr` feature, `arti-client` uses no keystore. Upstream,
    `tor-chanmgr` always enables `tor-keymgr/keymgr`, so a client built
    without `keymgr` still opened a keystore in `<state_dir>/keystore`. It
    could neither configure that keystore nor turn it off, and every
    connection to an onion service built key file paths containing the
    address. Restricted discovery (client authorization) keys now need the
    `keymgr` feature, which `full` includes.
  * New example, [`onion-forget`](crates/arti-client/examples/onion-forget.rs),
    for checking the result by hand.
  * New option `storage.in_memory`, off by default, to keep all state and
    cached directory information in memory only. See
    [Keeping everything in memory](#keeping-everything-in-memory).
* `tor-persist` and `tor-dirmgr`
  * In-memory versions of the persistent state (`MemStateMgr`) and of the
    directory cache (`DirMgrConfig::in_memory`), for `storage.in_memory`.
* [`arti-hardening`](crates/arti-hardening) (new crate), for the parts that
  concern the whole process:
  * `ZeroizingAllocator`, a global allocator that wipes every block of memory
    when it is freed, so that short-lived copies (formatted strings, key file
    paths, old hash table storage) do not stay readable.
  * `harden_process()`: on Linux it marks the process as not dumpable, which
    stops other processes of the same user from attaching a debugger or
    reading its memory, and disables core dumps.

### Using it

Call one of the new methods after every connection to an onion service,
whether it succeeded or failed:

```rust
let stream = tor_client.connect((onion_address, 80)).await;
tor_client.forget_all_hs_client_state()?;
let stream = stream?;
```

* Streams that are already open keep working. Only the state kept for reuse
  is dropped.
* The next connection to the same service starts from scratch: it fetches the
  descriptor again and builds a new tunnel, so reconnecting takes longer.
* A connection attempt that is still in progress is left alone, because it
  stores its result in the cache when it finishes. Calling `forget` after each
  of your own connections takes care of it.
* On a client that has never been bootstrapped, these methods do nothing and
  return `Ok`.

For the process as a whole, install the allocator and call `harden_process`
first thing in `main`:

```rust
use arti_hardening::ZeroizingAllocator;

#[global_allocator]
static GLOBAL: ZeroizingAllocator = ZeroizingAllocator::new();

fn main() -> anyhow::Result<()> {
    arti_hardening::harden_process()?;
    // ...
    Ok(())
}
```

### Keeping everything in memory

By default, as upstream, Arti stores its guards and other state in
`storage.state_dir`, and the Tor directory in `storage.cache_dir`. Unless you
use a keystore, no onion addresses are stored there, but the files show that
Tor was used, and when. To keep all of it in memory:

```rust
let config = TorClientConfigBuilder::in_memory().build()?;
let tor_client = TorClient::create_bootstrapped(config).await?;
```

or, in a configuration file:

```toml
[storage]
in_memory = true
```

The client then does not create, read or write any state, cache or lock files,
and ignores `state_dir` and `cache_dir`.

* Everything is lost when the `TorClient` is dropped. Every new client
  downloads the whole directory again, so starting takes longer than with a
  cache on disk.
* Every new client also chooses new guards. Doing that often is bad for
  anonymity in the long run, because every choice is another chance of picking
  a malicious relay. If you can, keep one `TorClient` for the whole run of the
  program.
* It cannot be combined with things that need files of their own. You get an
  error of kind `InvalidConfig`:
  * when creating a client with a native keystore or C Tor keystores. With the
    `keymgr` feature the native keystore is on by default: set
    `enabled = false` in `[storage.keystore]`.
  * when launching an onion service.
  * when bootstrapping, if `arti-client` was built with the `pt-client`
    feature, even if no pluggable transports are configured.
* It cannot be changed with `TorClient::reconfigure`.
* It covers the files that `arti-client` manages, not swap space or core dumps
  (`harden_process` disables the latter). The `arti` binary still writes its
  `storage.port_info_file`, unless you set that to `""`.

The [`in-memory-client`](crates/arti-client/examples/in-memory-client.rs)
example uses this option. Run it under `strace` to check the result.

### Checking it

The `onion-forget` example connects to an onion service, forgets it, and then
waits with the stream open, so that you can take a memory dump. It reads the
address from a file, because command line arguments and environment variables
stay in process memory until exit.

```
printf '%s' 'youronionaddress.onion' > addr.txt
cargo run --release -p arti-client --features onion-service-client \
    --example onion-forget -- addr.txt 80
# When it prints "ready", from another terminal:
gcore -o dump <PID>
grep -a -i -c '<base32 part of the address>' dump.<PID>    # expect 0
```

Run it again with a third argument, `keep`, to skip the forget step. Then the
address is expected to show up in the dump.

The example uses `ZeroizingAllocator` but does not call `harden_process`:
with it, `gcore` running as the same user could not take the dump.

### Known limits

These changes remove the long-lived copies. They do not make the address
impossible to find:

* While a connection is being made (descriptor download, introduction,
  rendezvous), the address is necessarily in memory.
* `HsId` is `Copy`, and its copies on the stack and in registers are not
  wiped. Without `ZeroizingAllocator`, neither are the copies left behind when
  the cache's hash table grows and moves to a new allocation.
* With the `keymgr` feature (part of `full`), the keystore is on by default,
  and every connection to an onion service builds key file paths that contain
  the address. Only `ZeroizingAllocator` wipes them when they are freed. If
  you do not use restricted discovery keys, turn the keystore off with
  `enabled = false` in `[storage.keystore]`, or in code with
  `builder.storage().keystore().enabled(BoolOrAuto::Explicit(false))`. Check
  that no other crate in your dependency tree turns on `arti-client/keymgr`:
  `cargo tree -e features -i arti-client | grep '"keymgr"'`.
* Logging: do not install a `tracing` subscriber at `debug` or `trace` level
  for Arti, and never call `safelog::disable_safe_logging`. The `Display`
  output of a `TorAddr` shows the full address.
* Copies held by the application itself are out of scope: a string literal in
  the binary, command line arguments, environment variables, or an HTTP `Host`
  header or TLS SNI sent over the stream.
* `harden_process` does not stop root (or `CAP_SYS_PTRACE`), and on systems
  other than Linux it does less (other Unix systems) or nothing (Windows). See
  also [`doc/dev/ZeroizeStrategy.md`](doc/dev/ZeroizeStrategy.md).

### Repository

GitHub Actions run `cargo fmt`, `clippy` and the tests of the changed crates,
check that the whole workspace builds, and run `cargo audit` (also daily, to
catch new advisories). The actions are pinned to commit hashes, and Dependabot
keeps them up to date.

## Links:

This is the README for the Arti project as a whole.
If you want to find more practical information
you might want to check out these links:

   * [The Arti website](https://arti.torproject.org)

   * [The README for the `arti` binary crate](./crates/arti/README.md),
     which includes instructions for how to run Arti with Tor Browser.

   * [Official source repository](https://gitlab.torproject.org/tpo/core/arti)

   * [API-level developer documentation](https://tpo.pages.torproject.net/core/doc/rust/arti_client/index.html)

   * [Guidelines for contributors](./CONTRIBUTING.md)

   * [Architectural overview](./doc/dev/Architecture.md)

   * [Compatibility guide](./doc/Compatibility.md)

   * [Supported third-party integrations](./doc/Integrations.md)

   * [Frequently Asked Questions](./doc/FAQ.md)

   * [Showcase](./doc/SHOWCASE.md)

## Why rewrite Tor in Rust?

Rust is *more secure than C*.  Despite our efforts, it's all too simple to
mess up when using a language that does not enforce memory safety.  We
estimate that at least half of our tracked security vulnerabilities would
have been impossible in Rust, and many of the others would have been very
unlikely.

Rust enables *faster development than C*. Because of Rust's expressiveness
and strong guarantees, we've found that we can be far more efficient and
confident writing code in Rust.  We hope that in the long run this will
improve the pace of our software development.

Arti is *more flexible than our C tor implementation*.  Unlike our C `tor`,
which was designed as SOCKS proxy originally, and whose integration features
were later "bolted on", Arti is designed from the ground up to work as a
modular, embeddable library that other applications can use.

Arti is *cleaner than our C tor implementation*.  Although we've tried to
develop C tor well, we've learned a lot since we started it back in 2002.
There are lots of places in the current C codebase where complicated
"spaghetti" relationships between different pieces of code make our software
needlessly hard to understand and improve.


## <a name="status"></a>Current status

Arti is a full-featured Tor client,
with support for all the relevant security features.
It can run and connect to onion services.
We believe that Arti is suitable for general client usage.

Currently (as of August 2026) we're working on
support for running Arti as a relay or directory authority.
(See [README_relay.md](./README_relay.md) for more information.)

## Building and using Arti

Arti can act as a SOCKS proxy that uses the Tor network.

We expect to be providing official binaries soon.
But, for now, you need to obtain a
[Rust](https://www.rust-lang.org/) development environment,
and build it yourself.

To try it out, compile and run the `arti` binary using the below. It will open a
SOCKS proxy on port 9150.

    $ cargo run -p arti --locked --release -- proxy

You can build a binary (but not run it) with:

    $ cargo build -p arti --locked --release

The result can be found as `target/release/arti`.

⚠ **Safety Note**: if you are using the default build options,
the compiler will include filesystem path information in the
binary that it generates.  If your path is sensitive (for example,
because it includes your username), you will want to take steps
to prevent this.  See [`doc/safer-build.md`](doc/safer-build.md)
for more information.

⚠ **Safety Note**: when building `arti` for "production use",
you should always use the `-p arti` option as documented above.
While a `cargo build` without specifying the `-p arti` will still build `arti`,
it may also enable unintended features (including experimental features)
due to cargo feature unification.

If you run into any trouble building the program, please have a
look at [the troubleshooting guide](doc/TROUBLESHOOTING.md).

### Custom compile-time options

Arti has a number of configurable
[Cargo features](https://doc.rust-lang.org/cargo/reference/features.html)
that, among other things, can affect which asynchronous runtime to use.

See in the
[Arti crate-level docs](https://tpo.pages.torproject.net/core/doc/rust/arti/index.html#compile-time-features)
for details.

## Using Arti as a library

The `arti` command line utility is built on top of the
[`arti_client`](https://tpo.pages.torproject.net/core/doc/rust/arti_client/index.html)
library (and its dependencies).

That library's API will allow you to
make connections over the Tor network,
and obtain streams/sinks usable from async Rust.

We make fairly frequent semver bumps to the Arti library API,
and to our lower-level crates.
However, in practice, we don't often make disruptive changes
that aren't easy to sort out in a dependency.
When using Arti as a library, you should be prepared to make regular updates,
bumping your versions requirement, not just `cargo update`.
`cargo upgrade` can help with this.

See [our version update and API compatibility policy](doc/Semver.md)
for more details.

## Minimum supported Rust Version

Our current Minimum Supported Rust Version (MSRV) is 1.92.

We may increase this MSRV as new Rust versions become available from the
upstream Rust project. We allow upgrades of our MSRV to Rust X.Y.Z if Rust X.Y.0
was released within the last 7 months.

We won't increase MSRV just because we can: we'll only do so when we have a
reason. (We don't guarantee that you'll agree with our reasoning; only that it
will exist.)

## <a name="reporting-bugs"></a> How can I report bugs?

When you find bugs, please report them
[on our bugtracker](https://gitlab.torproject.org/tpo/core/arti/).

If you don't already have an account there, you can [report a bug anonymously](https://anonticket.torproject.org/) or you can [request an account](https://anonticket.torproject.org/user/gitlab-account/create/).

## How can I help out?

Have a look at our [contributor guidelines](./CONTRIBUTING.md) for a few ideas
on how to get started.

## License

This code is licensed under either of

 * [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0)
 * [MIT license](https://opensource.org/licenses/MIT)

at your option.

**However**, some optional parts are licensed under the GNU Lesser General
Public License, version 3.0,
as indicated in the `Cargo.toml`.
This applies to `crates/equix` and `crates/hashx`.
See [`LGPL-and-rust.md`](./doc/LGPL-and-rust.md)
for discussion of issues concerning redistributing binaries
containing these crates.


## Contribution

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.

>(The above notice, or something like it, seems to be pretty standard in Rust
>projects, so I'm using it here too.  This instance of it is copied from
>the RustCrypto project's README.md file.)
