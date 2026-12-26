//! The state manager that a [`TorClient`](crate::TorClient) uses, on disk or in memory.

use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use tor_persist::FsStateMgr;
use tor_persist::{LockStatus, MemStateMgr, StateMgr};

/// The state manager for a client.
///
/// `storage.in_memory` decides which kind we use.
#[derive(Clone, Debug)]
pub(crate) enum UsingStateMgr {
    /// Our state is in files, within `storage.state_dir`.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    Disk(FsStateMgr),
    /// Our state is in memory only.
    Memory(MemStateMgr),
}

/// Evaluate `$body`, with `$mgr` bound to the state manager inside `$self`.
macro_rules! with_inner {
    { $self:ident, $mgr:ident => $body:expr } => {
        match $self {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            UsingStateMgr::Disk($mgr) => $body,
            UsingStateMgr::Memory($mgr) => $body,
        }
    }
}

impl UsingStateMgr {
    /// Return true if our state is in memory only.
    pub(crate) fn is_in_memory(&self) -> bool {
        matches!(self, UsingStateMgr::Memory(_))
    }

    /// Return the top-level directory where our state is stored,
    /// or `None` if it is in memory.
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            UsingStateMgr::Disk(mgr) => Some(mgr.path()),
            UsingStateMgr::Memory(_) => None,
        }
    }

    /// Return a future which resolves when every reference to this state manager
    /// has been dropped.
    #[cfg(feature = "experimental-api")]
    pub(crate) fn wait_for_unlock(
        &self,
    ) -> std::pin::Pin<Box<dyn futures::Future<Output = ()> + Send + Sync + 'static>> {
        with_inner! { self, mgr => Box::pin(mgr.wait_for_unlock()) }
    }
}

impl StateMgr for UsingStateMgr {
    fn load<D>(&self, key: &str) -> Result<Option<D>, tor_persist::Error>
    where
        D: DeserializeOwned,
    {
        with_inner! { self, mgr => mgr.load(key) }
    }

    fn store<S>(&self, key: &str, val: &S) -> Result<(), tor_persist::Error>
    where
        S: Serialize,
    {
        with_inner! { self, mgr => mgr.store(key, val) }
    }

    fn can_store(&self) -> bool {
        with_inner! { self, mgr => mgr.can_store() }
    }

    fn try_lock(&self) -> Result<LockStatus, tor_persist::Error> {
        with_inner! { self, mgr => mgr.try_lock() }
    }

    fn unlock(&self) -> Result<(), tor_persist::Error> {
        with_inner! { self, mgr => mgr.unlock() }
    }
}
