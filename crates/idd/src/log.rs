//! The driver's log goes to the debugger stream: the driver host has no
//! console, and no file it may write. Each line carries the seconds since the
//! driver's first, as a reader has nothing else to tell an interval by.

use core::fmt::Write;
use std::sync::OnceLock;
use std::time::Instant;

use log::{LevelFilter, Log, Metadata, Record};
use windows_sys::Win32::System::Diagnostics::Debug::OutputDebugStringA;

static SINCE: OnceLock<Instant> = OnceLock::new();

struct Debugger;

pub(crate) fn install() {
    let _ = SINCE.get_or_init(Instant::now);
    // Refused for a second `DriverEntry` in one host process, where the first
    // goes on.
    if log::set_logger(&Debugger).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

/// A line under construction: what does not fit is cut, never allocated.
struct Line {
    bytes: [u8; 512],
    len: usize,
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        // Two bytes stay free for the line's end and the terminator.
        let room = self.bytes.len() - 2 - self.len;
        let take = text.len().min(room);
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

impl Log for Debugger {
    fn enabled(&self, _: &Metadata) -> bool {
        true
    }

    fn log(&self, record: &Record) {
        let mut line = Line {
            bytes: [0; 512],
            len: 0,
        };
        let _ = write!(
            line,
            "{} [{:9.3}] {:5} {}",
            parsec_idd_proto::LOG,
            SINCE.get_or_init(Instant::now).elapsed().as_secs_f64(),
            record.level(),
            record.args()
        );
        line.bytes[line.len] = b'\n';
        // SAFETY: terminated, as the last byte is never written.
        unsafe { OutputDebugStringA(line.bytes.as_ptr()) };
    }

    fn flush(&self) {}
}
