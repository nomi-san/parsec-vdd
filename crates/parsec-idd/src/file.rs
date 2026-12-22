//! The file kept monitors come back from:
//! read and changed here, under a lock any user's controller takes, and
//! replaced whole so the driver never reads half of one.
//!
//! **Any user may change the file's folder, and an administrator's `vdd` writes
//! in it.** So a user could make the folder, or a file's name in it, a link to a
//! place only administrators may write: nothing is written through one.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parsec_idd_proto::settings::{FILE_NAME, FOLDER, MAX_FILE, Settings};
use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

use crate::controller::Error;

/// The lock's name, beside the file.
const LOCK: &str = "displays.lock";

/// The system's program-data directory, where the file's folder is: the
/// driver's installer makes that one and lets users write it.
fn root() -> Result<PathBuf, Error> {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .ok_or(Error::File)
}

/// What the file says; the defaults when there is none.
pub(crate) fn read() -> Result<Settings, Error> {
    read_in(&root()?)
}

fn read_in(root: &Path) -> Result<Settings, Error> {
    let file = match File::open(root.join(FOLDER).join(FILE_NAME)) {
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
    change_in(&root()?, deadline, change)
}

/// Whether the file's folder under `root`, or the one it's in, is a link.
fn linked(root: &Path) -> bool {
    Path::new(FOLDER)
        .ancestors()
        .filter(|part| !part.as_os_str().is_empty())
        .any(|part| {
            root.join(part)
                .symlink_metadata()
                .is_ok_and(|found| found.is_symlink())
        })
}

/// Whether the lock opened is the one in the folder under `root`, no link
/// followed on the way.
fn in_place(lock: &File, root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let mut path = [0u16; 1024];
    // SAFETY: a live handle, and a buffer of the length given.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            lock.as_raw_handle(),
            path.as_mut_ptr(),
            u32::try_from(path.len()).unwrap_or(0),
            0,
        )
    };
    // Zero for a failure, more than the buffer for a path it can't hold.
    usize::try_from(len)
        .ok()
        .and_then(|len| path.get(..len))
        .is_some_and(|path| {
            let place = root.join(FOLDER).join(LOCK);
            place
                .as_os_str()
                .eq_ignore_ascii_case(OsString::from_wide(path))
        })
}

fn change_in(
    root: &Path,
    deadline: Instant,
    change: impl FnOnce(&mut Settings),
) -> Result<Settings, Error> {
    // Before the lock, which would be made through it.
    if linked(root) {
        return Err(Error::Linked);
    }
    let folder = root.join(FOLDER);
    // The lock is a file opened by one holder at a time; the system lets it
    // go when its holder's process ends, however it ends.
    let lock = loop {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(folder.join(LOCK))
        {
            Ok(lock) => break lock,
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                // Another controller holds it: a write takes milliseconds.
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return Err(Error::File),
        }
    };
    // Again, as the folder may have been made a link since. Held, the lock keeps
    // it from being made one: the system makes a link of an empty folder alone.
    if !in_place(&lock, root) {
        return Err(Error::Linked);
    }
    let mut settings = read_in(root)?;
    change(&mut settings);
    let mut text = vec![0u8; MAX_FILE];
    let len = settings.write(&mut text).ok_or(Error::File)?;
    let fresh = folder.join(format!("{FILE_NAME}.{}", std::process::id()));
    // A new file, never one already there under the name: that may be a link.
    let _ = std::fs::remove_file(&fresh);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fresh)
        .and_then(|mut file| file.write_all(text.get(..len).unwrap_or(&[])))
        .and_then(|()| std::fs::rename(&fresh, folder.join(FILE_NAME)))
        .map_err(|_| {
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

    /// The file's folder in `root`, made as the installer makes it.
    fn folder(root: &Path) -> PathBuf {
        let folder = root.join(FOLDER);
        std::fs::create_dir_all(&folder).expect("the file's folder");
        folder
    }

    /// Make `at` a link to the folder `to`, as any user may.
    fn link(at: &Path, to: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([at, to])
            .output()
            .expect("cmd");
        assert!(made.status.success(), "{made:?}");
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(1)
    }

    fn holds_nothing(folder: &Path) -> bool {
        folder.read_dir().expect("a folder").next().is_none()
    }

    #[test]
    fn the_driver_reads_what_the_controller_writes() {
        let scratch = Scratch::new("written");
        let folder = folder(&scratch.0);
        let wanted = Mode::new(2560, 1440, 120);
        for slot in [3, 9] {
            let written = change_in(&scratch.0, soon(), |file| file.restore[slot] = Some(wanted));
            let written = written.expect("written");
            assert_eq!(written.restore[slot], Some(wanted));
            assert_eq!(read_in(&scratch.0), Ok(written), "read back here");
            let driver = driver::read_at(&folder.join(FILE_NAME)).expect("read");
            assert_eq!(driver, Some((written, 0)), "and by the driver");
        }
        assert_eq!(
            read_in(&scratch.0).map(|file| file.restore[3]),
            Ok(Some(wanted)),
            "the first change kept by the second"
        );
        // The lock and the file alone: nothing of a write stays beside them.
        assert_eq!(folder.read_dir().expect("a folder").count(), 2);
    }

    /// **Nothing is written through a link**: any user may make the folder one,
    /// and an administrator's `vdd` would write wherever it leads. Not even the
    /// lock is made there.
    #[test]
    fn a_linked_folder_is_not_written_through() {
        let scratch = Scratch::new("linked");
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a folder");

        let root = scratch.0.join("folder");
        let folder = folder(&root);
        std::fs::remove_dir(&folder).expect("empty");
        link(&folder, &elsewhere);
        assert_eq!(change_in(&root, soon(), |_| ()), Err(Error::Linked));
        assert!(holds_nothing(&elsewhere), "written through the folder");

        // The one it's in, with a folder of the same name where it leads.
        let root = scratch.0.join("parent");
        let inner = elsewhere.join("idd");
        std::fs::create_dir_all(&root).expect("a folder");
        std::fs::create_dir_all(&inner).expect("a folder");
        link(&root.join("ParsecDisplay"), &elsewhere);
        assert_eq!(change_in(&root, soon(), |_| ()), Err(Error::Linked));
        assert!(holds_nothing(&inner), "written through its parent");
    }

    /// The folder made a link after the first look and before the lock: the
    /// lock says where it is, whatever the folder is by now.
    #[test]
    fn a_lock_opened_through_a_link_is_not_in_place() {
        let scratch = Scratch::new("swapped");
        let here = folder(&scratch.0);
        let lock = |folder: &Path| File::create(folder.join(LOCK)).expect("a lock");
        assert!(in_place(&lock(&here), &scratch.0));

        std::fs::remove_file(here.join(LOCK)).expect("removed");
        std::fs::remove_dir(&here).expect("empty");
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a folder");
        link(&here, &elsewhere);
        let through = lock(&here);
        std::fs::remove_dir(&here).expect("the link");
        folder(&scratch.0);
        assert!(!linked(&scratch.0), "a folder again");
        assert!(!in_place(&through, &scratch.0));
    }

    /// The folder can't be made a link while the lock is held in it, which is
    /// what lets the rest be written by path.
    #[test]
    fn a_folder_with_the_lock_held_stays_a_folder() {
        let scratch = Scratch::new("pinned");
        let folder = folder(&scratch.0);
        let _lock = hold(&{
            let lock = folder.join(LOCK);
            std::fs::write(&lock, "").expect("a lock");
            lock
        });
        assert!(std::fs::remove_file(folder.join(LOCK)).is_err());
        assert!(std::fs::remove_dir_all(&folder).is_err());
        assert!(std::fs::rename(&folder, scratch.0.join("aside")).is_err());
    }

    /// Another file's name planted where the new file is written: the other
    /// file stays as it was.
    #[test]
    fn a_file_planted_under_the_new_ones_name_is_not_written_into() {
        let scratch = Scratch::new("planted");
        let folder = folder(&scratch.0);
        let other = scratch.0.join("other");
        std::fs::write(&other, "as it was").expect("written");
        let planted = folder.join(format!("{FILE_NAME}.{}", std::process::id()));
        std::fs::hard_link(&other, &planted).expect("a second name");
        assert!(change_in(&scratch.0, soon(), |_| ()).is_ok());
        assert_eq!(std::fs::read(&other).expect("read"), b"as it was");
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
