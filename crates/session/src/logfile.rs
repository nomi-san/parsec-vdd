//! A program's log: a line an event, its time first, in UTC. It goes to the
//! error output, which systemd keeps in the journal, and to a file, for a
//! program that something else started.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::folders;
use log::{Level, LevelFilter, Log, Metadata, Record};

/// The size past which a start moves the file aside and begins another.
const LIMIT: u64 = 1 << 20;

/// The log of this name, in the state folder.
pub fn path(name: &str) -> Option<PathBuf> {
    folders::state().map(|folder| folder.join(name))
}

struct Lines(Option<Mutex<File>>);

/// Log from `Info` up to the file of this name, for as long as the program
/// runs.
pub fn install(name: &str) {
    let file = path(name).and_then(|path| open(&path));
    let lines = Box::leak(Box::new(Lines(file.map(Mutex::new))));
    if log::set_logger(lines).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

fn open(path: &Path) -> Option<File> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    if std::fs::metadata(path).is_ok_and(|file| file.len() > LIMIT) {
        let _ = std::fs::rename(path, path.with_extension("1.log"));
    }
    OpenOptions::new().create(true).append(true).open(path).ok()
}

impl Log for Lines {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // The terminal it was started from may be gone.
        let _ = writeln!(std::io::stderr(), "{}", record.args());
        if let Some(file) = &self.0 {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let time = utc(now.unwrap_or_default().as_secs());
            let line = format!("{time} {:<5} {}\n", record.level(), record.args());
            let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// Seconds since 1970 as `2026-12-23 14:05:09Z`.
fn utc(seconds: u64) -> String {
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Years counted from March have their leap day last: Howard Hinnant's
    // civil_from_days.
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = era * 400 + year + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

#[cfg(test)]
mod tests {
    use super::utc;

    #[test]
    fn tells_the_time() {
        // As `date -u -d @SECONDS` has them.
        assert_eq!(utc(0), "1970-01-01 00:00:00Z");
        assert_eq!(utc(951_782_399), "2000-02-28 23:59:59Z");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(utc(1_798_034_709), "2026-12-23 14:05:09Z");
        assert_eq!(utc(4_107_542_400), "2100-03-01 00:00:00Z");
    }
}
