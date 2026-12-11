# arti-hardening

Process-level memory hardening for programs that embed Arti.

This crate is part of
[arti-tor-hardened](https://github.com/Rexolt/arti-tor-hardened), a fork of
Arti whose goal is that the address of an onion service a client connected to
cannot be recovered from a memory dump of the process. The changes inside Arti
remove the long-lived copies of the address; this crate deals with what is
left at the level of the whole process.

## `ZeroizingAllocator`

A global allocator that overwrites every block of memory with zeroes before
freeing it. Without it, freed memory keeps its old contents until it is
reused, so short-lived copies of sensitive values (formatted strings, key
file paths, a hash table's old storage after it grew) stay readable in a
memory dump long after they were dropped.

```rust,ignore
use arti_hardening::ZeroizingAllocator;

#[global_allocator]
static GLOBAL: ZeroizingAllocator = ZeroizingAllocator::new();
```

Every `realloc` is done as allocate, copy, wipe the old block, free it, so a
block that moves never leaves its old contents behind. This costs some speed:
a memset on every free, and no in-place `realloc`.

It does not cover the stack, or memory that C libraries allocate with their
own allocator.

## `harden_process`

Call it early in `main`:

```rust,ignore
arti_hardening::harden_process()?;
```

On Linux and Android it marks the process as not dumpable
(`prctl(PR_SET_DUMPABLE, 0)`), which stops other processes of the same user
from attaching a debugger or reading `/proc/<pid>/mem`, and sets the core
dump size limit to zero. On other Unix systems it only does the latter. On
other platforms it returns an error of kind `Unsupported`.

It does not protect against root (or `CAP_SYS_PTRACE`).
