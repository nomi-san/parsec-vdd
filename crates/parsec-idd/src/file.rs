//! The file kept monitors come back from:
//! read and changed here, under a lock any user's controller takes, and
//! replaced whole so the driver never reads half of one.

use std::io::{ErrorKind, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use parsec_idd_proto::settings::{FILE_NAME, FOLDER, MAX_FILE, Settings};

use crate::controller::Error;

/// The file's folder, which the driver's installer makes and lets users write.
fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("ProgramData")?).join(FOLDER))
}

/// What the file says; the defaults when there is none.
pub(crate) fn read() -> Result<Settings, Error> {
    let path = folder().ok_or(Error::File)?.join(FILE_NAME);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Settings::default()),
        Err(_) => return Err(Error::File),
    };
    let mut text = Vec::new();
    let limit = u64::try_from(MAX_FILE).unwrap_or(u64::MAX);
    file.take(limit)
        .read_to_end(&mut text)
        .map_err(|_| Error::File)?;
    Ok(Settings::parse(&text).0)
}

/// Change the file: read it, change it, write it whole, all under the lock.
pub(crate) fn change(
    deadline: Instant,
    change: impl FnOnce(&mut Settings),
) -> Result<Settings, Error> {
    let folder = folder().ok_or(Error::File)?;
    // The lock is a file opened by one holder at a time; the system lets it
    // go when its holder's process ends, however it ends.
    let _lock = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(folder.join("displays.lock"))
        {
            Ok(lock) => break lock,
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                // Another controller holds it: a write takes milliseconds.
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return Err(Error::File),
        }
    };
    let mut settings = read()?;
    change(&mut settings);
    let mut text = vec![0u8; MAX_FILE];
    let len = settings.write(&mut text).ok_or(Error::File)?;
    let fresh = folder.join(format!("{FILE_NAME}.{}", std::process::id()));
    std::fs::write(&fresh, text.get(..len).unwrap_or(&[])).map_err(|_| Error::File)?;
    std::fs::rename(&fresh, folder.join(FILE_NAME)).map_err(|_| {
        let _ = std::fs::remove_file(&fresh);
        Error::File
    })?;
    Ok(settings)
}

/// The driver's own reader, the source it's built from, for the tests below: its
/// crate links only with the driver kit, so it has none of its own.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../idd/src/file.rs"]
mod driver;

#[cfg(test)]
mod tests {
    use super::*;
    use parsec_idd_proto::modes::Mode;
    use std::path::Path;

    /// A folder of the test's own, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("idd-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).expect("a folder");
            Self(folder)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Hold `path` so that no other program can open it.
    fn hold(path: &Path) -> std::fs::File {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("the file to itself")
    }

    /// **The driver takes only a missing file for none.** One another program
    /// has to itself for a moment is read once it's let go, and one it keeps is
    /// an error: taken for none, no kept display came back when the driver
    /// started, and a reload moved every display to the default GPU.
    #[test]
    fn the_driver_tells_a_file_it_cannot_read_from_none() {
        let scratch = Scratch::new("held");
        let path = scratch.0.join(FILE_NAME);
        assert!(matches!(driver::read_at(&path), Ok(None)), "no file");

        std::fs::write(&path, "gpu 10de\nmonitor 2 1920x1080@60\n").expect("written");
        let kept = |read: std::io::Result<Option<(Settings, u32)>>| {
            read.expect("read").expect("there").0.restore[2]
        };
        assert_eq!(
            kept(driver::read_at(&path)),
            Some(Mode::new(1920, 1080, 60))
        );

        let held = hold(&path);
        let reader = std::thread::spawn({
            let path = path.clone();
            move || driver::read_at(&path)
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!reader.is_finished(), "answered while the file was held");
        drop(held);
        assert_eq!(
            kept(reader.join().expect("no panic")),
            Some(Mode::new(1920, 1080, 60)),
            "let go after a moment"
        );

        let _held = hold(&path);
        assert!(driver::read_at(&path).is_err(), "kept");
    }
}
