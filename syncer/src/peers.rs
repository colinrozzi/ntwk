//! The peers folder: the addresses this machine's syncers listen on, a file each, and the nodes elsewhere that a
//! person listed, a line each: an address, that and its node's key, or only the key (peers/peers.pact).
//!
//! A process can't take its file out if it's killed, so it holds a lock on it for as long as it's
//! listed: the system lets go of that however the process ends. Whoever reads the folder removes a
//! file nobody holds. Only files named [`HELD`] say they're held: any other was written by a person
//! (a tunnel to another machine), or by an ntwk from before the lock, and stays.

use std::fs::{File, TryLockError};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How the name of a file ends that's locked while its process lives
const HELD: &str = ".held";

/// An address in the folder, until this is dropped or the process ends
pub(crate) struct Listed {
    path: PathBuf,
    /// holds the lock
    _file: File,
}

impl Drop for Listed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// List an address this process listens on
pub(crate) fn list(dir: &Path, address: &str) -> Result<Listed, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = address.replace(':', "_");
    let path = dir.join(format!("{name}{HELD}"));
    let mut file = hold(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.set_len(0).and_then(|_| file.rewind()).and_then(|_| file.write_all(address.as_bytes())).map_err(|e| format!("{}: {e}", path.display()))?;
    // left by an ntwk from before the lock that was killed: the address is this process's now
    let _ = std::fs::remove_file(dir.join(name));
    Ok(Listed { path, _file: file })
}

/// The file at `path`, made if there's none, and locked
fn hold(path: &Path) -> std::io::Result<File> {
    // a reader may have it for a moment, to see whether anyone does, and may remove it just then
    for _ in 0..100 {
        let file = File::options().create(true).truncate(false).read(true).write(true).open(path)?;
        match file.try_lock() {
            Ok(()) if is_at(&file, path) => return Ok(file),
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Err(std::io::Error::other("listed by another process"))
}

/// Whether the file at `path` is this one still, not another made since
fn is_at(file: &File, path: &Path) -> bool {
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Every line listed, in the order of their files' names, once the files of processes that are gone are removed. An
/// error if the folder can't be read, which isn't the same as nobody being listed
pub(crate) fn listed(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut paths = std::fs::read_dir(dir)?.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths.iter().filter_map(|p| read(p)).flat_map(|text| text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect::<Vec<_>>()).collect())
}

fn read(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    // if locks don't work here, it isn't known to be gone, so it's kept
    if path.to_string_lossy().ends_with(HELD) && file.try_lock().is_ok() {
        // with the lock, nobody else removes it or lists itself in it meanwhile
        if is_at(&file, path) {
            let _ = std::fs::remove_file(path);
        }
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_listed_while_its_held() {
        let dir = tempfile::tempdir().unwrap();
        let a = list(dir.path(), "127.0.0.1:1").unwrap();
        assert_eq!(listed(dir.path()).unwrap(), ["127.0.0.1:1"]);
        assert!(list(dir.path(), "127.0.0.1:1").is_err(), "one holds it at a time");
        drop(a);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_address_nobody_holds_is_removed_or_taken_again() {
        let dir = tempfile::tempdir().unwrap();
        let left = dir.path().join("127.0.0.1_1.held");
        std::fs::write(&left, "127.0.0.1:1").unwrap();
        assert!(listed(dir.path()).unwrap().is_empty());
        assert!(!left.exists());

        std::fs::write(&left, "127.0.0.1:1, and more").unwrap();
        let _a = list(dir.path(), "127.0.0.1:1").unwrap();
        assert_eq!(listed(dir.path()).unwrap(), ["127.0.0.1:1"]);
    }

    #[test]
    fn other_files_stay_but_for_an_old_one_of_the_same_address() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("box"), "127.0.0.1:7904\n").unwrap();
        std::fs::write(dir.path().join("127.0.0.1_1"), "127.0.0.1:1").unwrap();
        std::fs::write(dir.path().join("127.0.0.1_2"), "127.0.0.1:2").unwrap();
        let _a = list(dir.path(), "127.0.0.1:1").unwrap();
        let mut all = listed(dir.path()).unwrap();
        all.sort();
        assert_eq!(all, ["127.0.0.1:1", "127.0.0.1:2", "127.0.0.1:7904"]);
    }

    /// Readers and a process that lists itself over and over: it's never removed while it's held
    #[test]
    fn a_reader_never_removes_one_thats_held() {
        let dir = tempfile::tempdir().unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        listed(dir.path()).unwrap();
                    }
                });
            }
            let mut lost = 0;
            for _ in 0..500 {
                let Ok(a) = list(dir.path(), "127.0.0.1:1") else {
                    lost += 1;
                    continue;
                };
                std::thread::yield_now();
                lost += !is_at(&a._file, &a.path) as u32;
                // as a killed process would: let go, and left there
                a._file.unlock().unwrap();
                std::mem::forget(a);
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(lost, 0);
        });
    }
}
