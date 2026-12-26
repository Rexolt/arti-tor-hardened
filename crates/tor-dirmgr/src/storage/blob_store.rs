//! Storage for "blobs": documents that are too large to keep in sqlite.

use super::InputString;
use crate::{Error, Result};

use fs_mistrust::CheckedDir;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::path::{Component, Path, PathBuf};
use std::result::Result as StdResult;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use web_time_compat::SystemTimeExt;

/// A place to store blobs, by name.
///
/// This is a handle: clones refer to the same blobs.
#[derive(Clone, Debug)]
pub(super) enum BlobStore {
    /// Every blob is a file within this directory.
    Disk(CheckedDir),
    /// Every blob is an entry in this map, and nothing is on disk.
    Memory(Arc<Mutex<HashMap<String, MemoryBlob>>>),
}

/// A blob in a [`BlobStore::Memory`].
#[derive(Debug)]
pub(super) struct MemoryBlob {
    /// The contents of the blob.
    ///
    /// These can be several megabytes long, so we share them with whoever is reading them.
    contents: Arc<[u8]>,
    /// The time when the blob was stored.
    modified: SystemTime,
}

impl BlobStore {
    /// Return a new empty `BlobStore` that keeps its blobs in memory.
    pub(super) fn new_in_memory() -> Self {
        BlobStore::Memory(Arc::default())
    }

    /// Read a blob, mapping it from the disk if possible.
    ///
    /// Return `None` if there is no such blob.
    pub(super) fn read(&self, name: &str) -> Result<Option<InputString>> {
        match self {
            BlobStore::Disk(dir) => {
                let file = match dir.open(name, OpenOptions::new().read(true)) {
                    Ok(file) => file,
                    Err(fs_mistrust::Error::NotFound(_)) => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                InputString::load(file)
                    .map(Some)
                    .map_err(|err| Error::CacheFile {
                        action: "loading",
                        fname: PathBuf::from(name),
                        error: Arc::new(err),
                    })
            }
            BlobStore::Memory(blobs) => {
                let blobs = blobs.lock().expect("poisoned lock");
                Ok(blobs
                    .get(name)
                    .map(|blob| InputString::from_shared(Arc::clone(&blob.contents))))
            }
        }
    }

    /// Store a blob, replacing any previous blob with the same name.
    pub(super) fn write_and_replace(
        &self,
        name: &str,
        contents: &[u8],
    ) -> StdResult<(), fs_mistrust::Error> {
        match self {
            BlobStore::Disk(dir) => dir.write_and_replace(name, contents),
            BlobStore::Memory(blobs) => {
                if !is_plain_filename(name) {
                    return Err(fs_mistrust::Error::InvalidSubdirectory);
                }
                let blob = MemoryBlob {
                    contents: contents.into(),
                    modified: SystemTime::get(),
                };
                let mut blobs = blobs.lock().expect("poisoned lock");
                blobs.insert(name.to_owned(), blob);
                Ok(())
            }
        }
    }

    /// Remove a blob.
    ///
    /// On disk, it is an error if there is no such blob.
    pub(super) fn remove<P: AsRef<Path>>(&self, name: P) -> StdResult<(), fs_mistrust::Error> {
        match self {
            BlobStore::Disk(dir) => dir.remove_file(name),
            BlobStore::Memory(blobs) => {
                // (All of our names are UTF-8.)
                if let Some(name) = name.as_ref().to_str() {
                    blobs.lock().expect("poisoned lock").remove(name);
                }
                Ok(())
            }
        }
    }

    /// Return the name of every blob, and the time when it was stored.
    ///
    /// On disk, this can include files that we did not create.
    pub(super) fn list(&self) -> Result<Vec<(OsString, SystemTime)>> {
        match self {
            BlobStore::Disk(dir) => dir
                .read_directory(".")?
                .flatten()
                .map(|ent| {
                    let modified =
                        ent.metadata()
                            .and_then(|md| md.modified())
                            .map_err(|io_error| Error::CacheFile {
                                action: "getting metadata",
                                fname: ent.file_name().into(),
                                error: Arc::new(io_error),
                            })?;
                    Ok((ent.file_name(), modified))
                })
                .collect(),
            BlobStore::Memory(blobs) => {
                let blobs = blobs.lock().expect("poisoned lock");
                Ok(blobs
                    .iter()
                    .map(|(name, blob)| (name.into(), blob.modified))
                    .collect())
            }
        }
    }

    /// Return the name of every blob.
    ///
    /// Unlike [`list`](Self::list), this doesn't need to look at any metadata.
    pub(super) fn names(&self) -> Result<HashSet<OsString>> {
        match self {
            BlobStore::Disk(dir) => Ok(dir
                .read_directory(".")?
                .flatten()
                .map(|ent| ent.file_name())
                .collect()),
            BlobStore::Memory(blobs) => {
                let blobs = blobs.lock().expect("poisoned lock");
                Ok(blobs.keys().map(OsString::from).collect())
            }
        }
    }

    /// Return a path that describes the location of a blob, for use in messages.
    pub(super) fn path_for_error(&self, name: &str) -> PathBuf {
        match self {
            BlobStore::Disk(dir) => dir.join(name).unwrap_or_else(|_| name.into()),
            BlobStore::Memory(_) => name.into(),
        }
    }

    /// Change the time when a blob in memory was stored.
    #[cfg(test)]
    pub(super) fn set_modified(&self, name: &str, modified: SystemTime) {
        let BlobStore::Memory(blobs) = self else {
            panic!("not an in-memory store");
        };
        let mut blobs = blobs.lock().expect("poisoned lock");
        blobs.get_mut(name).expect("no such blob").modified = modified;
    }
}

/// Return true if `name` is a single filename, and not any other kind of path.
fn is_plain_filename(name: &str) -> bool {
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        // The comparison rejects names like "abc/", which has only one component.
        (Some(Component::Normal(only)), None) => only == OsStr::new(name),
        _ => false,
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
    use std::time::Duration;

    /// Run `check` on an empty `BlobStore` of each kind.
    fn on_each_backend(check: fn(BlobStore)) {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dir = fs_mistrust::Mistrust::new_dangerously_trust_everyone()
            .verifier()
            .secure_dir(tmp_dir.path())
            .unwrap();
        check(BlobStore::Disk(dir));
        check(BlobStore::new_in_memory());
    }

    #[test]
    fn write_read_remove() {
        on_each_backend(|store| {
            assert!(store.read("a").unwrap().is_none());
            assert!(store.names().unwrap().is_empty());

            let before = SystemTime::get() - Duration::from_secs(60);
            store.write_and_replace("a", b"first").unwrap();
            store.write_and_replace("b", b"other").unwrap();
            store.write_and_replace("a", b"second").unwrap();
            let after = SystemTime::get() + Duration::from_secs(60);

            assert_eq!(store.read("a").unwrap().unwrap().as_ref(), b"second");
            assert_eq!(store.read("b").unwrap().unwrap().as_ref(), b"other");
            assert_eq!(store.names().unwrap().len(), 2);
            let mut listed = store.list().unwrap();
            listed.sort();
            assert_eq!(listed.len(), 2);
            assert_eq!(listed[0].0, "a");
            assert_eq!(listed[1].0, "b");
            assert!(listed.iter().all(|(_, t)| (before..after).contains(t)));

            store.remove("a").unwrap();
            assert!(store.read("a").unwrap().is_none());
            let names = store.names().unwrap();
            assert!(names.contains(OsStr::new("b")) && names.len() == 1);
        });
    }

    #[test]
    fn bad_names_are_rejected() {
        on_each_backend(|store| {
            for name in ["..", "../abcd", "/abcd"] {
                assert!(store.write_and_replace(name, b"x").is_err(), "{name:?}");
            }
            for name in ["abcd", "abcd..", "..abcd..", ".abcd"] {
                assert!(store.write_and_replace(name, b"x").is_ok(), "{name:?}");
            }
        });

        // There are no subdirectories in memory.
        let store = BlobStore::new_in_memory();
        for name in ["", ".", "./abcd", "abcd/", "ab/cd"] {
            assert!(store.write_and_replace(name, b"x").is_err(), "{name:?}");
        }
        assert!(store.names().unwrap().is_empty());
    }

    #[test]
    fn memory_clones_share_blobs() {
        let store = BlobStore::new_in_memory();
        let clone = store.clone();
        store.write_and_replace("a", b"contents").unwrap();
        let blob = clone.read("a").unwrap().unwrap();

        // Removing a blob doesn't affect anybody who is still using it.
        clone.remove("a").unwrap();
        assert!(store.read("a").unwrap().is_none());
        assert_eq!(blob.as_str().unwrap(), "contents");

        // It isn't an error if the blob is already gone.
        store.remove("a").unwrap();
    }

    #[test]
    fn memory_reads_do_not_copy() {
        let store = BlobStore::new_in_memory();
        store.write_and_replace("a", b"contents").unwrap();
        let blob1 = store.read("a").unwrap().unwrap();
        let blob2 = store.read("a").unwrap().unwrap();
        assert!(std::ptr::eq(blob1.as_ref(), blob2.as_ref()));
    }
}
