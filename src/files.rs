//! Writing files so a crash never leaves half of one, and doing many small
//! file operations on a few threads.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Write `bytes` to `path` via a temporary file beside it and a rename,
/// making its folder if needed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, false)
}

/// `write_atomic` for a file only its owner may read (mode 0600 from the
/// first byte, so a secret in it is never briefly readable by others).
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, true)
}

/// `value` as pretty JSON, written with `write_atomic`.
pub fn write_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    write_atomic(
        path,
        &serde_json::to_vec_pretty(value).map_err(io::Error::other)?,
    )
}

/// `value` as pretty JSON, written with `write_private`.
pub fn write_json_private(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    write_private(
        path,
        &serde_json::to_vec_pretty(value).map_err(io::Error::other)?,
    )
}

fn write_via_temp(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let written = create(&tmp, bytes, private).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn create(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    if private {
        f.sync_all()?;
    }
    Ok(())
}

/// `work` over `items` split across up to eight threads, each taking at
/// least `per_lane` items (each item's work is a few small file reads or a
/// flush to disk, so a long list is worth spreading); the results in order.
pub fn in_lanes<T: Sync, R: Send>(
    items: &[T],
    per_lane: usize,
    work: impl Fn(usize, &T) -> Option<R> + Sync,
) -> Vec<R> {
    let lanes = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = items.len().div_ceil(lanes).max(per_lane).max(1);
    if items.len() <= chunk {
        // One lane's worth: no thread to spawn.
        return items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| work(i, item))
            .collect();
    }
    let work = &work;
    std::thread::scope(|s| {
        let lanes: Vec<_> = items
            .chunks(chunk)
            .enumerate()
            .map(|(lane, items)| {
                s.spawn(move || {
                    items
                        .iter()
                        .enumerate()
                        .filter_map(|(i, item)| work(lane * chunk + i, item))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        lanes
            .into_iter()
            .flat_map(|lane| lane.join().expect("file work doesn't panic"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_private_file_is_the_owners_alone_and_no_temp_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/secret.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["secret.json"]);
    }

    #[test]
    fn lanes_keep_the_order_and_drop_nones() {
        let items: Vec<usize> = (0..100).collect();
        let odd = in_lanes(&items, 3, |i, &n| {
            assert_eq!(i, n);
            (n % 2 == 1).then_some(n)
        });
        assert_eq!(odd, (0..100).filter(|n| n % 2 == 1).collect::<Vec<_>>());
    }
}
