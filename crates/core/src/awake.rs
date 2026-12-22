//! Keeping virtual displays awake.
//!
//! Windows lets the refresh signal of an indirect display, as every virtual
//! one is, sleep while no program waits for it. A picture that's done then can
//! hang until something wakes the signal, up to a second later, and **the whole
//! desktop with it**, real monitors too: measured on Windows 11 24H2, with
//! parsec-idd's displays and with Parsec VDD's alike. One program that waits
//! for each refresh prevents that, for next to no processor time.
//!
//! It must be in the person's own session. In a service's Windows only pretends
//! to wait, so neither a driver nor the service can do it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use log::{info, warn};
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTERTYPE, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMT_WAITFORVERTICALBLANKEVENT, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid,
    D3DKMTQueryAdapterInfo, D3DKMTWaitForVerticalBlankEvent, KMTQAITYPE_ADAPTERTYPE,
};
use windows_sys::Win32::Devices::Display::QDC_ONLY_ACTIVE_PATHS;
use windows_sys::Win32::Foundation::LUID;

use crate::topology::{paths, source_name};

/// How long until a display that can't be waited for is tried again: it's off,
/// or its mode is changing.
const AGAIN: Duration = Duration::from_millis(250);
/// So many waits in a row, each over sooner than any display refreshes, wait
/// for nothing: the display is tried again later, rather than asked on and on.
const SOON: Duration = Duration::from_micros(500);
const EARLY: u32 = 16;

/// The bit of an adapter's type that says it's an indirect display's.
const INDIRECT: u32 = 1 << 6;

/// A picture of the desktop's, as Windows counts them: which of an adapter's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    /// The adapter's LUID, its own until it restarts.
    adapter: u64,
    number: u32,
}

/// The waits for the refresh of each virtual display, a thread each. Dropped,
/// they end.
#[derive(Debug, Default)]
pub struct Awake {
    waits: Vec<Wait>,
}

impl Awake {
    /// Look at the desktop: keep each virtual display it has awake, whoever's
    /// it is, and no other. To be done again now and then, as displays come
    /// and go.
    pub fn look(&mut self) {
        // Where Windows won't say, as for a moment while it rearranges the
        // monitors, all stays as it is.
        let Some(shown) = paths(QDC_ONLY_ACTIVE_PATHS) else {
            return;
        };
        let mut found: Vec<(Source, String)> = Vec::new();
        for path in &shown {
            let source = Source {
                adapter: joined(path.sourceInfo.adapterId),
                number: path.sourceInfo.id,
            };
            // Two monitors can show one picture.
            if found.iter().all(|(known, _)| *known != source) && is_indirect(source.adapter) {
                found.push((source, source_name(path)));
            }
        }
        let sources: Vec<Source> = found.iter().map(|(source, _)| *source).collect();
        if self.keep(&sources, Refresh::of, AGAIN) {
            let names: Vec<&str> = found.iter().map(|(_, name)| name.as_str()).collect();
            if names.is_empty() {
                info!("No virtual display to keep awake any more");
            } else {
                info!("Virtual displays kept awake: {}", names.join(", "));
            }
        }
    }

    /// Wait for these and for no others: whether that's another set than
    /// before.
    fn keep<W: Waits + 'static>(
        &mut self,
        sources: &[Source],
        open: fn(Source) -> Option<W>,
        again: Duration,
    ) -> bool {
        let before = self.waits.len();
        self.waits.retain(|wait| sources.contains(&wait.source));
        let mut changed = self.waits.len() != before;
        for &source in sources {
            if self.waits.iter().all(|wait| wait.source != source) {
                match Wait::begin(source, open, again) {
                    Ok(wait) => {
                        self.waits.push(wait);
                        changed = true;
                    }
                    Err(error) => warn!("Can't keep a virtual display awake ({error})"),
                }
            }
        }
        changed
    }
}

/// Something to wait for the next refresh of.
trait Waits {
    /// False where it can't be waited for.
    fn wait(&mut self) -> bool;
}

/// A thread that waits for one display's every refresh, for nothing but to
/// have waited.
#[derive(Debug)]
struct Wait {
    source: Source,
    stop: Arc<AtomicBool>,
    thread: Thread,
}

impl Wait {
    fn begin<W: Waits + 'static>(
        source: Source,
        open: fn(Source) -> Option<W>,
        again: Duration,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name(format!("awake-{}", source.number))
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    if let Some(refresh) = open(source) {
                        follow(refresh, &stopped);
                    }
                    if !stopped.load(Ordering::Relaxed) {
                        // Woken by the drop.
                        thread::park_timeout(again);
                    }
                }
            })?
            .thread()
            .clone();
        Ok(Self {
            source,
            stop,
            thread,
        })
    }
}

/// Wait for refresh after refresh, for as long as there's one to wait for.
fn follow(mut refresh: impl Waits, stopped: &AtomicBool) {
    let mut early = 0;
    while early < EARLY && !stopped.load(Ordering::Relaxed) {
        let asked = Instant::now();
        if !refresh.wait() {
            return;
        }
        early = if asked.elapsed() < SOON { early + 1 } else { 0 };
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        // It ends by itself with the refresh it waits for.
        self.stop.store(true, Ordering::Relaxed);
        self.thread.unpark();
    }
}

/// A display's refresh, by the kernel's own call: no factory, no output and no
/// device to keep.
struct Refresh {
    adapter: Adapter,
    number: u32,
}

impl Refresh {
    fn of(source: Source) -> Option<Self> {
        Some(Self {
            adapter: Adapter::open(source.adapter)?,
            number: source.number,
        })
    }
}

impl Waits for Refresh {
    fn wait(&mut self) -> bool {
        let wait = D3DKMT_WAITFORVERTICALBLANKEVENT {
            hAdapter: self.adapter.0,
            hDevice: 0,
            VidPnSourceId: self.number,
        };
        // SAFETY: an open adapter.
        unsafe { D3DKMTWaitForVerticalBlankEvent(&wait) >= 0 }
    }
}

/// An adapter as the kernel has it open, closed when dropped.
struct Adapter(u32);

impl Adapter {
    fn open(luid: u64) -> Option<Self> {
        let mut open = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: LUID {
                LowPart: luid as u32,
                HighPart: ((luid >> 32) as u32).cast_signed(),
            },
            hAdapter: 0,
        };
        // SAFETY: `open` takes the answer.
        (unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } >= 0).then_some(Self(open.hAdapter))
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        // SAFETY: an open adapter, closed once.
        unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 }) };
    }
}

/// Whether the adapter is an indirect display's: a driver's with no screen of
/// its own, which hands the pictures to some program or device.
fn is_indirect(luid: u64) -> bool {
    let Some(adapter) = Adapter::open(luid) else {
        return false;
    };
    let mut kind = D3DKMT_ADAPTERTYPE::default();
    let mut ask = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter.0,
        Type: KMTQAITYPE_ADAPTERTYPE,
        pPrivateDriverData: (&raw mut kind).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERTYPE>() as u32,
    };
    // SAFETY: an open adapter, and `kind` takes the answer, as long as it says.
    let told = unsafe { D3DKMTQueryAdapterInfo(&mut ask) } >= 0;
    // SAFETY: a number, whichever way it's read.
    told && unsafe { kind.Anonymous.Value } & INDIRECT != 0
}

fn joined(luid: LUID) -> u64 {
    u64::from(luid.LowPart) | (u64::from(luid.HighPart.cast_unsigned()) << 32)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    /// What came of a made-up display's refresh: how often it was opened and
    /// waited for, and how many wait for it now. One for each test's displays.
    #[derive(Default)]
    struct Seen {
        opened: AtomicU32,
        waited: AtomicU32,
        waiting: AtomicU32,
    }

    static STEADY: Seen = Seen::new();
    static OTHER: Seen = Seen::new();
    static GONE: Seen = Seen::new();
    static OFF: Seen = Seen::new();

    impl Seen {
        const fn new() -> Self {
            Self {
                opened: AtomicU32::new(0),
                waited: AtomicU32::new(0),
                waiting: AtomicU32::new(0),
            }
        }

        fn open(&'static self, takes: Duration, waits: bool) -> Option<Fake> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            self.waiting.fetch_add(1, Ordering::SeqCst);
            Some(Fake {
                seen: self,
                takes,
                waits,
            })
        }
    }

    struct Fake {
        seen: &'static Seen,
        takes: Duration,
        waits: bool,
    }

    impl Waits for Fake {
        fn wait(&mut self) -> bool {
            self.seen.waited.fetch_add(1, Ordering::SeqCst);
            thread::sleep(self.takes);
            self.waits
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.seen.waiting.fetch_sub(1, Ordering::SeqCst);
        }
    }

    const REFRESH: Duration = Duration::from_millis(4);

    fn source(number: u32) -> Source {
        Source { adapter: 7, number }
    }

    fn until(what: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !what() {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn a_display_is_waited_for_while_it_is_there() {
        fn open(source: Source) -> Option<Fake> {
            match source.number {
                0 => STEADY.open(REFRESH, true),
                _ => OTHER.open(REFRESH, true),
            }
        }
        let mut awake = Awake::default();
        assert!(awake.keep(&[source(0), source(1)], open, AGAIN));
        assert!(until(
            || STEADY.waited.load(Ordering::SeqCst) > 3 && OTHER.waited.load(Ordering::SeqCst) > 3
        ));
        assert!(
            !awake.keep(&[source(0), source(1)], open, AGAIN),
            "the same"
        );
        assert!(awake.keep(&[source(0)], open, AGAIN));
        assert!(until(|| OTHER.waiting.load(Ordering::SeqCst) == 0));
        let so_far = STEADY.waited.load(Ordering::SeqCst);
        assert!(until(|| STEADY.waited.load(Ordering::SeqCst) > so_far + 3));
        assert_eq!(STEADY.opened.load(Ordering::SeqCst), 1, "by the same wait");
        drop(awake);
        assert!(until(|| STEADY.waiting.load(Ordering::SeqCst) == 0));
    }

    /// One whose refresh can't be waited for, or is said to be over at once,
    /// is tried again after a while and never asked on and on.
    #[test]
    fn a_display_that_is_off_is_tried_again() {
        fn open(source: Source) -> Option<Fake> {
            match source.number {
                0 => GONE.open(Duration::ZERO, false),
                _ => OFF.open(Duration::ZERO, true),
            }
        }
        let mut awake = Awake::default();
        awake.keep(&[source(0), source(1)], open, Duration::from_millis(40));
        assert!(until(
            || GONE.opened.load(Ordering::SeqCst) >= 3 && OFF.opened.load(Ordering::SeqCst) >= 3
        ));
        let (gone, off) = (&GONE.waited, &OFF.waited);
        assert!(gone.load(Ordering::SeqCst) <= GONE.opened.load(Ordering::SeqCst));
        let waited = off.load(Ordering::SeqCst);
        assert!(waited <= OFF.opened.load(Ordering::SeqCst) * EARLY);
        // Asleep for long till the next try, it still ends when it's dropped.
        drop(awake);
        let mut awake = Awake::default();
        let so_far = GONE.opened.load(Ordering::SeqCst);
        awake.keep(&[source(0)], open, Duration::from_secs(60));
        assert!(until(|| GONE.opened.load(Ordering::SeqCst) > so_far));
        let stop = Arc::clone(&awake.waits[0].stop);
        drop(awake);
        assert!(until(|| Arc::strong_count(&stop) == 1), "the thread's gone");
    }

    /// This PC's own desktop, whatever it has: looked at, and let go again.
    #[test]
    fn looks_at_the_desktop() {
        let mut awake = Awake::default();
        awake.look();
        let found = awake.waits.len();
        awake.look();
        assert_eq!(awake.waits.len(), found);
        assert!(!is_indirect(u64::MAX), "no such adapter");
    }
}
