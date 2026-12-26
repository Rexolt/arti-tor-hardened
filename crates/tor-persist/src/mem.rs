//! StateMgr that keeps its values in memory, and never touches the disk.

use crate::err::{Action, ErrorSource, Resource};
use crate::{Error, LockStatus, Result, StateMgr};
use futures::FutureExt as _;
use oneshot_fused_workaround as oneshot;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A state manager that keeps everything in memory.
///
/// Nothing is ever read from or written to the disk:
/// the stored values are lost when the last reference to them is dropped.
///
/// # Sharing and locking
///
/// Clones of a `MemStateMgr` share their values _and_ their lock,
/// like clones of an [`FsStateMgr`](crate::FsStateMgr) do.
///
/// Every call to [`MemStateMgr::new`] makes a new, empty storage,
/// which no other `MemStateMgr` can see or lock.
/// To get a second manager that competes for the lock on the same storage
/// (as another process would, for files on disk),
/// use [`MemStateMgr::new_manager`].
///
/// As with every [`StateMgr`], you need to call [`try_lock`](StateMgr::try_lock)
/// before you can store anything.
///
/// # Limitations
///
/// Values are kept as JSON documents, so this manager only accepts objects
/// that can be serialized as JSON.
/// They are not wiped from memory when they are replaced or dropped.
#[derive(Clone, Debug)]
pub struct MemStateMgr {
    /// Inner reference-counted storage.
    inner: Arc<Mutex<MemStateMgrInner>>,
}

/// The inner state of a MemStateMgr.
#[derive(Debug)]
struct MemStateMgrInner {
    /// True if this manager, and all references to it, hold the lock on
    /// the storage.
    lock_held: bool,
    /// The underlying shared storage object.
    storage: Arc<Mutex<MemStateMgrStorage>>,
    /// A oneshot sender that is used to alert other tasks when this manager is
    /// finally dropped.
    ///
    /// It is a sender for Void because we never actually want to send anything here;
    /// we only want to generate canceled events.
    #[allow(dead_code)] // the only purpose of this field is to be dropped.
    dropped_tx: oneshot::Sender<void::Void>,
    /// Cloneable handle which resolves when this manager is dropped.
    dropped_rx: futures::future::Shared<oneshot::Receiver<void::Void>>,
}

impl MemStateMgrInner {
    /// Construct a new unlocked `MemStateMgrInner`, using `storage`.
    fn new(storage: Arc<Mutex<MemStateMgrStorage>>) -> Self {
        let (dropped_tx, dropped_rx) = oneshot::channel();
        MemStateMgrInner {
            lock_held: false,
            storage,
            dropped_tx,
            dropped_rx: dropped_rx.shared(),
        }
    }

    /// Release the lock, if we hold it. Otherwise, do nothing.
    fn unlock(&mut self) {
        if self.lock_held {
            self.lock_held = false;
            let mut storage = self.storage.lock().expect("Lock poisoned");
            storage.lock_available = true;
        }
    }
}

/// Implementation type for [`MemStateMgr`]: represents an underlying
/// storage system that can be shared by multiple MemStateMgr instances
/// at a time, only one of which can hold the lock.
//
// Note on poisoning: we never run code from outside this module
// (such as `Serialize` implementations) with either of our mutexes held.
// Nothing that we do run there can panic, so neither mutex can get poisoned.
#[derive(Debug)]
struct MemStateMgrStorage {
    /// True if nobody currently holds the lock for this storage.
    lock_available: bool,
    /// Map from key to JSON-encoded values.
    ///
    /// We serialize our values so that we don't have to use `Any`,
    /// and so that they behave in the same way as values stored on disk.
    entries: HashMap<String, String>,
}

impl Default for MemStateMgr {
    fn default() -> Self {
        Self::new()
    }
}

impl MemStateMgr {
    /// Create a new empty unlocked [`MemStateMgr`].
    pub fn new() -> Self {
        let storage = MemStateMgrStorage {
            lock_available: true,
            entries: HashMap::new(),
        };
        Self::from_storage(Arc::new(Mutex::new(storage)))
    }

    /// Create a new unlocked [`MemStateMgr`] that shares the same
    /// underlying storage with this one.
    #[must_use]
    pub fn new_manager(&self) -> Self {
        let inner = self.inner.lock().expect("Lock poisoned");
        Self::from_storage(Arc::clone(&inner.storage))
    }

    /// Create a new unlocked [`MemStateMgr`] that uses `storage`.
    fn from_storage(storage: Arc<Mutex<MemStateMgrStorage>>) -> Self {
        MemStateMgr {
            inner: Arc::new(Mutex::new(MemStateMgrInner::new(storage))),
        }
    }

    /// Return a future which resolves when this manager, and all of its clones,
    /// have been dropped.
    ///
    /// This is the counterpart of
    /// [`FsStateMgr::wait_for_unlock`](crate::FsStateMgr::wait_for_unlock).
    pub fn wait_for_unlock(
        &self,
    ) -> impl futures::Future<Output = ()> + Send + Sync + 'static + use<> {
        let inner = self.inner.lock().expect("Lock poisoned");
        inner.dropped_rx.clone().map(|_| ())
    }

    /// Return an error Resource corresponding to a given `key`.
    fn err_resource(&self, key: &str) -> Resource {
        Resource::Temporary {
            key: key.to_string(),
        }
    }
}

impl StateMgr for MemStateMgr {
    fn load<D>(&self, key: &str) -> Result<Option<D>>
    where
        D: DeserializeOwned,
    {
        // Copy the value, so that we don't hold our locks while deserializing it.
        let value = {
            let inner = self.inner.lock().expect("Lock poisoned");
            let storage = inner.storage.lock().expect("Lock poisoned");
            storage.entries.get(key).cloned()
        };
        value
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(|e| Error::new(e, Action::Loading, self.err_resource(key)))
    }

    fn store<S>(&self, key: &str, val: &S) -> Result<()>
    where
        S: Serialize,
    {
        // Do this first, so that we don't hold our locks while serializing.
        let val = serde_json::to_string(val)
            .map_err(|e| Error::new(e, Action::Storing, self.err_resource(key)))?;

        let inner = self.inner.lock().expect("Lock poisoned");
        if !inner.lock_held {
            return Err(Error::new(
                ErrorSource::NoLock,
                Action::Storing,
                Resource::Manager,
            ));
        }
        let mut storage = inner.storage.lock().expect("Lock poisoned");
        storage.entries.insert(key.to_string(), val);
        Ok(())
    }

    fn can_store(&self) -> bool {
        let inner = self.inner.lock().expect("Lock poisoned");

        inner.lock_held
    }

    fn try_lock(&self) -> Result<LockStatus> {
        let mut inner = self.inner.lock().expect("Lock poisoned");
        if inner.lock_held {
            return Ok(LockStatus::AlreadyHeld);
        }

        let mut storage = inner.storage.lock().expect("Lock poisoned");
        if storage.lock_available {
            storage.lock_available = false;
            drop(storage); // release borrow
            inner.lock_held = true;
            Ok(LockStatus::NewlyAcquired)
        } else {
            Ok(LockStatus::NoLock)
        }
    }

    fn unlock(&self) -> Result<()> {
        let mut inner = self.inner.lock().expect("Lock poisoned");
        inner.unlock();
        Ok(())
    }
}

impl Drop for MemStateMgrInner {
    fn drop(&mut self) {
        self.unlock();
    }
}

#[cfg(test)]
mod test {
    // @@ begin test lint list maintained by maint/add_warning @@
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
    //! <!-- @@ end test lint list maintained by maint/add_warning @@ -->
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
    struct Ex1 {
        v1: u32,
        v2: u64,
    }
    #[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
    struct Ex2 {
        s1: String,
        s2: String,
    }
    #[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
    enum OldEnum {
        Variant1,
    }
    #[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
    enum NewEnum {
        Variant1,
        Variant2,
    }

    #[test]
    fn basic_tests() {
        let mgr = MemStateMgr::new();
        let v1 = Ex1 { v1: 8, v2: 99 };
        let s1 = Ex2 {
            s1: "Hello".into(),
            s2: "World".into(),
        };

        assert_eq!(mgr.load::<Ex1>("item1").unwrap(), None);
        assert!(matches!(
            mgr.store("item1", &v1).unwrap_err().source(),
            ErrorSource::NoLock
        ));

        assert!(!mgr.can_store());
        assert_eq!(mgr.try_lock().unwrap(), LockStatus::NewlyAcquired);
        assert!(mgr.can_store());

        assert!(mgr.store("item1", &v1).is_ok());
        assert_eq!(mgr.load::<Ex1>("item1").unwrap(), Some(v1));
        assert!(mgr.load::<Ex2>("item1").is_err());

        assert!(mgr.store("item2", &s1).is_ok());
        assert_eq!(mgr.load::<Ex2>("item2").unwrap(), Some(s1));
        assert!(mgr.load::<Ex1>("item2").is_err());

        let v2 = Ex1 { v1: 10, v2: 12 };
        assert!(mgr.store("item1", &v2).is_ok());
        assert_eq!(mgr.load::<Ex1>("item1").unwrap(), Some(v2));
    }

    #[test]
    fn lock_blocking() {
        let mgr = MemStateMgr::new();

        assert!(!mgr.can_store());

        let mgr2 = mgr.new_manager();

        assert_eq!(mgr.try_lock().unwrap(), LockStatus::NewlyAcquired);
        assert_eq!(mgr.try_lock().unwrap(), LockStatus::AlreadyHeld);
        assert!(mgr.can_store());

        assert!(!mgr2.can_store());
        assert_eq!(mgr2.try_lock().unwrap(), LockStatus::NoLock);
        assert!(!mgr2.can_store());

        drop(mgr);
        assert_eq!(mgr2.try_lock().unwrap(), LockStatus::NewlyAcquired);
        assert!(mgr2.can_store());
    }

    #[test]
    fn clones_share_lock_and_entries() {
        let mgr = MemStateMgr::new();
        let clone = mgr.clone();
        let v1 = Ex1 { v1: 8, v2: 99 };

        assert_eq!(mgr.try_lock().unwrap(), LockStatus::NewlyAcquired);
        assert!(clone.can_store());
        clone.store("item1", &v1).unwrap();
        assert_eq!(mgr.load::<Ex1>("item1").unwrap(), Some(v1));

        // Dropping a clone doesn't release the lock; an explicit unlock does, for all clones.
        drop(clone);
        assert!(mgr.can_store());
        let clone = mgr.clone();
        mgr.unlock().unwrap();
        assert!(!clone.can_store());
    }

    #[test]
    fn separate_managers_share_nothing() {
        let mgr1 = MemStateMgr::new();
        let mgr2 = MemStateMgr::new();
        let v1 = Ex1 { v1: 8, v2: 99 };

        // Neither one keeps the other from getting its lock.
        assert_eq!(mgr1.try_lock().unwrap(), LockStatus::NewlyAcquired);
        assert_eq!(mgr2.try_lock().unwrap(), LockStatus::NewlyAcquired);

        mgr1.store("item1", &v1).unwrap();
        assert_eq!(mgr2.load::<Ex1>("item1").unwrap(), None);
    }

    /// A panic in somebody's `Serialize` implementation must not make the
    /// state manager unusable for everybody else.
    #[test]
    fn panicking_serialize_does_not_poison() {
        struct Explosive;
        impl Serialize for Explosive {
            fn serialize<S: serde::Serializer>(
                &self,
                _: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                panic!("boom")
            }
        }

        let mgr = MemStateMgr::new();
        assert!(mgr.try_lock().unwrap().held());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = mgr.store("item1", &Explosive);
        }));
        assert!(result.is_err());

        let v1 = Ex1 { v1: 8, v2: 99 };
        mgr.store("item1", &v1).unwrap();
        assert_eq!(mgr.load::<Ex1>("item1").unwrap(), Some(v1));
    }

    #[test]
    fn wait_for_unlock() {
        use futures::FutureExt as _;

        let mgr = MemStateMgr::new();
        let clone = mgr.clone();
        let mut wait = std::pin::pin!(mgr.wait_for_unlock());

        // As with FsStateMgr, this waits for the last reference to go away.
        assert!(wait.as_mut().now_or_never().is_none());
        drop(mgr);
        assert!(wait.as_mut().now_or_never().is_none());
        drop(clone);
        assert!(wait.as_mut().now_or_never().is_some());
    }

    #[test]
    fn typesafe_handles() {
        use crate::DynStorageHandle;
        let mgr = MemStateMgr::new();

        let h1: DynStorageHandle<Ex1> = mgr.clone().create_handle("foo");
        let h2: DynStorageHandle<Ex2> = mgr.clone().create_handle("bar");
        let h3: DynStorageHandle<Ex2> = mgr.clone().create_handle("baz");

        let v1 = Ex1 { v1: 1, v2: 2 };
        let s1 = Ex2 {
            s1: "aaa".into(),
            s2: "bbb".into(),
        };
        let s2 = Ex2 {
            s1: "jj".into(),
            s2: "yrfmstbyes".into(),
        };

        assert!(matches!(
            h1.store(&v1).unwrap_err().source(),
            ErrorSource::NoLock
        ));
        assert!(mgr.try_lock().unwrap().held());
        assert!(h1.can_store());
        assert!(h1.store(&v1).is_ok());

        assert!(h2.can_store());
        assert!(h2.store(&s1).is_ok());
        assert!(h3.load().unwrap().is_none());
        assert!(h3.store(&s2).is_ok());

        assert_eq!(h1.load().unwrap(), Some(v1));
        assert_eq!(h2.load().unwrap(), Some(s1));
        assert_eq!(h3.load().unwrap(), Some(s2));
    }

    #[test]
    fn futureproof() {
        use crate::Futureproof;

        let v1 = Ex1 { v1: 8, v2: 99 };

        let v1_ser = serde_json::to_string(&v1).unwrap();

        let v1_as_ex1: Futureproof<Ex1> = serde_json::from_str(&v1_ser).unwrap();
        let v1_as_ex2: Futureproof<Ex2> = serde_json::from_str(&v1_ser).unwrap();
        assert!(v1_as_ex1.clone().into_option().is_some());
        assert!(v1_as_ex2.into_option().is_none());

        assert_eq!(serde_json::to_string(&v1_as_ex1).unwrap(), v1_ser);
    }

    #[test]
    fn futureproof_enums() {
        use crate::Futureproof;

        let new1 = NewEnum::Variant1;
        let new2 = NewEnum::Variant2;

        let new1_ser = serde_json::to_string(&new1).unwrap();
        let new2_ser = serde_json::to_string(&new2).unwrap();

        let old1: Futureproof<OldEnum> = serde_json::from_str(&new1_ser).unwrap();
        let old2: Futureproof<OldEnum> = serde_json::from_str(&new2_ser).unwrap();

        assert!(old1.into_option().is_some());
        assert!(old2.into_option().is_none());
    }
}
