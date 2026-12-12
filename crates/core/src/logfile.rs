//! A log file: one line an event, local time first. The file is made new at
//! each start and when it grows past its limit, the three before kept as
//! `*.1.log` (the latest) to `*.3.log`; made new rather than opened, so a
//! link left in its place is never written through.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use log::{Level, LevelFilter, Log, Metadata, Record};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

struct FileLog {
    path: PathBuf,
    limit: u64,
    file: Mutex<Option<(File, u64)>>,
}

/// Log to `path`, from `Info` up.
pub fn install(path: &Path, limit: u64) -> io::Result<()> {
    let file = renew(path)?;
    // The logger lives as long as the process.
    log::set_logger(Box::leak(Box::new(FileLog {
        path: path.to_path_buf(),
        limit,
        file: Mutex::new(Some((file, 0))),
    })))
    .map_err(|error| io::Error::other(error.to_string()))?;
    log::set_max_level(LevelFilter::Info);
    Ok(())
}

/// How many old files are kept.
const KEPT: u32 = 3;

/// Move the old files along, the oldest out, and make a new one.
fn renew(path: &Path) -> io::Result<File> {
    let old = |n: u32| path.with_extension(format!("{n}.log"));
    for n in (1..KEPT).rev() {
        let _ = std::fs::rename(old(n), old(n + 1));
    }
    let _ = std::fs::rename(path, old(1));
    OpenOptions::new().write(true).create_new(true).open(path)
}

impl Log for FileLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // SAFETY: plain data, filled in by the call.
        let mut now: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: `now` takes the answer.
        unsafe { GetLocalTime(&mut now) };
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {:<5} {}\r\n",
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
            now.wSecond,
            now.wMilliseconds,
            record.level(),
            record.args()
        );
        let mut slot = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|(_, size)| *size > self.limit) {
            *slot = renew(&self.path).ok().map(|file| (file, 0));
        }
        if let Some((file, size)) = slot.as_mut()
            && file.write_all(line.as_bytes()).is_ok()
        {
            *size += line.len() as u64;
        }
    }

    fn flush(&self) {
        if let Some((file, _)) = self
            .file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_three_old_files() {
        let folder = std::env::temp_dir().join(format!("vdd-logfile-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("service.log");
        for run in 1..=5 {
            let mut file = super::renew(&path).unwrap();
            std::io::Write::write_all(&mut file, format!("run {run}").as_bytes()).unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(read("service.log"), "run 5");
        assert_eq!(read("service.1.log"), "run 4");
        assert_eq!(read("service.3.log"), "run 2");
        assert!(!folder.join("service.4.log").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
