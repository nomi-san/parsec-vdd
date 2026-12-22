//! The file kept monitors come back from:
//! read here when the adapter starts and when a controller asks, never
//! written -- a user-mode driver may not, and the controller does.

use std::io::{ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

use parsec_idd_proto::settings::{FILE_NAME, FOLDER, MAX_FILE, Settings};

/// How many times a file that can't be read is tried, and how long between:
/// another program can have it to itself for a moment, as a backup or a virus
/// scanner does. About a second in all, well within what the class allows a
/// callback.
const TRIES: u32 = 20;
const BETWEEN: Duration = Duration::from_millis(50);

/// Where the file is: the system's program-data directory, which every
/// account's environment names, the driver's own included.
fn path() -> Option<PathBuf> {
    let root = std::env::var_os("ProgramData")?;
    Some(PathBuf::from(root).join(FOLDER).join(FILE_NAME))
}

/// What the file says, and how many of its lines could not be read; none when
/// there is no file. **A file that's there and can't be read is an error, not
/// no file**: taken for none, it would bring no kept monitor back and move the
/// others to another GPU.
pub(crate) fn read() -> Result<Option<(Settings, u32)>> {
    path().map_or(Ok(None), |path| read_at(&path))
}

/// [`read`], of the file at `path`: what the controller's tests read by.
pub(crate) fn read_at(path: &Path) -> Result<Option<(Settings, u32)>> {
    let mut tried = 1;
    loop {
        match read_once(path) {
            Ok(text) => return Ok(Some(Settings::parse(&text))),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) if tried == TRIES => return Err(error),
            Err(_) => std::thread::sleep(BETWEEN),
        }
        tried += 1;
    }
}

fn read_once(path: &Path) -> Result<Vec<u8>> {
    let mut text = Vec::new();
    let limit = u64::try_from(MAX_FILE).unwrap_or(u64::MAX);
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut text)?;
    Ok(text)
}
