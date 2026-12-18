//! Keeping Parsec VDD's displays: pinging the driver, unplugging the
//! displays before the machine sleeps and plugging them back after it wakes,
//! bringing back the recorded displays when keeping starts and the ones the
//! driver takes out when it misses the pings, and the fallback display. The
//! service runs this, and nothing else: without it Parsec VDD takes no display.
//!
//! One worker does every add and remove, a step at a time, and takes the
//! next command between steps: the driver holds each add and remove about
//! 3 s, so a sleep must not wait behind a long restore.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::mem;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use parsec_vdd::{HARDWARE_ID, INDEX_BASE, MONITOR_ID, PING_INTERVAL, Vdd};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};

use crate::display;
use crate::driver::{DeviceState, DriverKind};
use crate::keeper::{Mark, Ticker, keep_timers_honoured};
use crate::pnp;
use crate::settings::{self, Settings};
use crate::standby::{self, Standby};

/// How often the worker looks around while there's nothing to do.
const TICK: Duration = Duration::from_secs(2);
/// How long the device tree may take to show an add or a remove.
const SETTLE: Duration = Duration::from_secs(3);
/// No fallback display this soon after the driver opens or the machine
/// wakes: monitors take a moment to show.
const FALLBACK_GRACE: Duration = Duration::from_secs(10);
/// Failed pings in a row, 100 ms apart, before the driver counts as gone.
const LOST_AFTER: u32 = 10;
/// Parsec VDD's indices run 0 to 15.
const SLOTS: u32 = 16;
/// Failed adds in a row before plugging gives up.
const TRIES: u32 = 5;
/// How long modern standby must last before the displays go out: Windows
/// enters and leaves it within a second at times, as when power is plugged
/// in.
const SETTLE_STANDBY: Duration = Duration::from_secs(2);
/// How long a wake must hold before the displays come back: Windows sends a
/// wake notice and a new sleep notice within milliseconds at times, as
/// Windows 10 does in modern standby and on its way from standby to
/// hibernate, and plugging back between them leaves a display in for sleep.
const SETTLE_WAKE: Duration = Duration::from_secs(2);
/// The arrival of a display this worker added that the device tree doesn't
/// show yet: newer than any.
const JUST_ADDED: u64 = u64::MAX;
/// How long the driver's watchdog waits for a ping.
const WATCHDOG: Duration = Duration::from_secs(1);
/// The watchdog takes out a display every 3 s: when none went for this long,
/// it isn't at it.
const TAKING: Duration = Duration::from_secs(5);
/// How often to look while it may be.
const TAKING_TICK: Duration = Duration::from_millis(500);
/// A loss this long after the one before isn't one of a row.
const LOSS_ROW: Duration = Duration::from_secs(60);

/// How to keep.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The folder of `state.conf`, the record of the displays to bring back;
    /// none keeps no record.
    pub state: Option<PathBuf>,
}

/// Commands for a running [`Upkeep`], from any thread.
#[derive(Debug, Clone)]
pub struct Control {
    commands: Sender<Command>,
}

#[derive(Debug)]
enum Command {
    /// The sleep notice: unplug; the sender hears when every display is out.
    Suspend(Option<SyncSender<()>>),
    /// The resume notice.
    Resume,
    /// An edge of modern standby, logged at `at`, a FILETIME.
    Standby {
        edge: Standby,
        at: u64,
    },
    /// From the pinger: the driver heard no ping for this long, more than
    /// [`WATCHDOG`].
    Unheard(Duration),
    Stop {
        unplug: bool,
    },
}

impl Control {
    /// The machine is about to sleep: unplug the displays, newest first.
    /// Waits up to `wait` for them all to be out; true when they are.
    pub fn suspend(&self, wait: Duration) -> bool {
        if wait.is_zero() {
            let _ = self.commands.send(Command::Suspend(None));
            return false;
        }
        let (done, out) = mpsc::sync_channel(1);
        self.commands.send(Command::Suspend(Some(done))).is_ok() && out.recv_timeout(wait).is_ok()
    }

    /// The machine woke: plug the displays back.
    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    /// An edge of modern standby, logged at `at`, a FILETIME. Standby that
    /// lasts unplugs as a sleep notice does, and leaving it plugs back. An
    /// exit only to sleep, hibernate or shut down leaves the displays out,
    /// and so does one logged before the last sleep notice, which can be
    /// heard after it.
    pub fn standby(&self, edge: Standby, at: u64) {
        let _ = self.commands.send(Command::Standby { edge, at });
    }
}

/// Keeping Parsec VDD's displays, until [`Upkeep::stop`].
#[derive(Debug)]
pub struct Upkeep {
    control: Control,
    worker: Option<JoinHandle<()>>,
}

impl Upkeep {
    /// Start keeping, bringing the recorded displays back when the settings
    /// say so.
    pub fn start(options: Options) -> io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let pinger = commands.clone();
        let worker = thread::Builder::new()
            .name("upkeep".into())
            .spawn(move || Worker::new(options, inbox).run(pinger))?;
        Ok(Self {
            control: Control { commands },
            worker: Some(worker),
        })
    }

    pub fn control(&self) -> Control {
        self.control.clone()
    }

    /// Stop keeping. With `unplug` the displays are taken out newest first
    /// before the pings stop; without, the driver removes them itself a
    /// second or so after the last ping.
    pub fn stop(mut self, unplug: bool) {
        self.end(unplug);
    }

    fn end(&mut self, unplug: bool) {
        if let Some(worker) = self.worker.take() {
            let _ = self.control.commands.send(Command::Stop { unplug });
            let _ = worker.join();
        }
    }
}

impl Drop for Upkeep {
    fn drop(&mut self) {
        self.end(false);
    }
}

/// What the worker and the pinger share.
#[derive(Default)]
struct Shared {
    vdd: Mutex<Option<Arc<Vdd>>>,
    /// Off while the displays are out for sleep.
    pinging: AtomicBool,
    /// Pings that failed in a row.
    failures: AtomicU32,
    stop: AtomicBool,
}

impl Shared {
    fn vdd(&self) -> Option<Arc<Vdd>> {
        self.vdd
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_vdd(&self, vdd: Option<Vdd>) {
        *self.vdd.lock().unwrap_or_else(PoisonError::into_inner) = vdd.map(Arc::new);
        self.failures.store(0, Ordering::Relaxed);
    }
}

/// Ping every [`PING_INTERVAL`] while pinging is on, on a timer the system
/// neither coarsens nor stretches. The driver hears nothing while Windows
/// rearranges its displays, however long that takes: the worker is told when
/// it was too long.
fn ping(shared: &Shared, worker: &Sender<Command>) {
    keep_timers_honoured();
    // SAFETY: this thread's pseudo-handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let ticker = Ticker::new(PING_INTERVAL)
        .inspect_err(|error| warn!("No waitable timer ({error}); pinging on sleeps"))
        .ok();
    // When the last ping that was answered was sent.
    let mut heard: Option<Instant> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        if shared.pinging.load(Ordering::Relaxed)
            && let Some(vdd) = shared.vdd()
        {
            let sent = Instant::now();
            if vdd.ping().is_ok() {
                shared.failures.store(0, Ordering::Relaxed);
                let gap = heard
                    .replace(sent)
                    .map_or(Duration::ZERO, |at| at.elapsed());
                if gap > WATCHDOG {
                    let _ = worker.send(Command::Unheard(gap));
                }
            } else {
                shared.failures.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            heard = None;
        }
        match &ticker {
            Some(ticker) => ticker.wait(),
            None => thread::sleep(PING_INTERVAL),
        }
    }
}

#[derive(Debug)]
enum Phase {
    /// The driver isn't open yet; bring back `restore` once it is.
    Opening { restore: BTreeSet<u32> },
    /// Adding displays until `target` is there. The driver gives each add
    /// the lowest free index, so reaching an index past a gap adds
    /// `fillers` on the way, which go once it's reached.
    Plugging {
        target: BTreeSet<u32>,
        fillers: BTreeSet<u32>,
    },
    /// Keeping: recording the displays, and the fallback display.
    Awake,
    /// Taking every display out, newest first, for sleep; `saved` comes
    /// back after it.
    Unplugging { saved: BTreeSet<u32> },
    /// Out for sleep.
    Asleep { saved: BTreeSet<u32> },
}

/// Displays the driver's watchdog may be taking out: past [`WATCHDOG`] with
/// no ping it takes out every one, whatever pings come after.
#[derive(Debug)]
struct Losing {
    /// What to bring back.
    saved: BTreeSet<u32>,
    /// How many were there last, and since when.
    left: usize,
    since: Instant,
}

/// What the watchdog has done so far.
#[derive(Debug, PartialEq, Eq)]
enum Loss {
    /// It may still be at it.
    Unsure,
    /// Every display is out.
    All,
    /// It isn't at it, or is done.
    Over,
}

impl Losing {
    /// With `present` displays there now.
    fn look(&mut self, present: usize) -> Loss {
        if present == 0 && !self.saved.is_empty() {
            return Loss::All;
        }
        if present != self.left {
            self.left = present;
            self.since = Instant::now();
        }
        if self.since.elapsed() < TAKING {
            Loss::Unsure
        } else {
            Loss::Over
        }
    }
}

struct Worker {
    inbox: Receiver<Command>,
    shared: Arc<Shared>,
    state: Option<PathBuf>,
    settings: Settings,
    stamp: Option<SystemTime>,
    /// The displays recorded to bring back.
    record: BTreeSet<u32>,
    /// A new set of displays seen once; recorded when seen again.
    pending: Option<BTreeSet<u32>>,
    phase: Phase,
    /// Parsec VDD's displays as last seen, and when each arrived.
    known: BTreeMap<u32, u64>,
    /// How many other monitors there were.
    others: usize,
    /// The fallback display, while it's there.
    fallback: Option<u32>,
    fallback_after: Instant,
    /// When this worker last added or removed a display.
    changed: Option<Instant>,
    /// Who waits for the unplugging to end.
    waiters: Vec<SyncSender<()>>,
    /// Displays this worker removed lately, which the device tree may
    /// still show.
    removed: BTreeMap<u32, Instant>,
    /// When the last sleep notice came, as a FILETIME.
    slept_at: u64,
    /// When modern standby began, until it has lasted [`SETTLE_STANDBY`].
    entering: Option<Instant>,
    /// When a wake notice came, until it has held for [`SETTLE_WAKE`].
    waking: Option<Instant>,
    /// Inside modern standby, as the System log tells: Windows 10 sends
    /// wake and sleep notices in it that don't end it.
    in_standby: bool,
    losing: Option<Losing>,
    /// How many times in a row the watchdog took the displays, and when last.
    losses: u32,
    lost_at: Option<Instant>,
    /// Adds that failed in a row.
    failures: u32,
    /// The last warning, so a lasting fault is told once.
    warned: String,
}

impl Worker {
    fn new(options: Options, inbox: Receiver<Command>) -> Self {
        let settings = Settings::load();
        let record = options
            .state
            .as_deref()
            .map(settings::recorded)
            .unwrap_or_default();
        let restore = if settings.restore {
            record.clone()
        } else {
            BTreeSet::new()
        };
        Self {
            inbox,
            shared: Arc::default(),
            state: options.state,
            stamp: settings::modified(),
            settings,
            record,
            pending: None,
            phase: Phase::Opening { restore },
            known: BTreeMap::new(),
            others: 0,
            fallback: None,
            fallback_after: Instant::now() + FALLBACK_GRACE,
            changed: None,
            waiters: Vec::new(),
            removed: BTreeMap::new(),
            slept_at: 0,
            entering: None,
            waking: None,
            in_standby: false,
            losing: None,
            losses: 0,
            lost_at: None,
            failures: 0,
            warned: String::new(),
        }
    }

    fn run(mut self, pings: Sender<Command>) {
        let mark = Mark::hold()
            .inspect_err(|error| warn!("Can't mark that something keeps the displays ({error})"))
            .ok();
        let shared = self.shared.clone();
        let pinger = thread::Builder::new()
            .name("ping".into())
            .spawn(move || ping(&shared, &pings))
            .inspect_err(|error| warn!("Can't start pinging ({error})"))
            .ok();
        info!(
            "Keeping Parsec VDD's displays: restore {}, fallback {}, recorded {}",
            on(self.settings.restore),
            on(self.settings.fallback),
            list(&self.record)
        );
        let unplug = loop {
            if let ControlFlow::Break(unplug) = self.next() {
                break unplug;
            }
        };
        self.finish(unplug);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(pinger) = pinger {
            let _ = pinger.join();
        }
        drop(mark);
        info!("Stopped keeping");
    }

    /// A command if one waits, else a step; a tick's rest when there was
    /// nothing to do.
    fn next(&mut self) -> ControlFlow<bool> {
        match self.inbox.try_recv() {
            Ok(command) => return self.handle(command),
            Err(TryRecvError::Disconnected) => return ControlFlow::Break(false),
            Err(TryRecvError::Empty) => {}
        }
        if self.step() {
            return ControlFlow::Continue(());
        }
        let mut wait = TICK;
        if let Some(since) = self.entering {
            wait = wait.min(SETTLE_STANDBY.saturating_sub(since.elapsed()));
        }
        if let Some(since) = self.waking {
            wait = wait.min(SETTLE_WAKE.saturating_sub(since.elapsed()));
        }
        if self.losing.is_some() {
            wait = wait.min(TAKING_TICK);
        }
        match self.inbox.recv_timeout(wait) {
            Ok(command) => self.handle(command),
            Err(RecvTimeoutError::Timeout) => ControlFlow::Continue(()),
            Err(RecvTimeoutError::Disconnected) => ControlFlow::Break(false),
        }
    }

    fn handle(&mut self, command: Command) -> ControlFlow<bool> {
        match command {
            Command::Suspend(waiter) => {
                self.slept_at = standby::system_time();
                self.entering = None;
                if self.waking.take().is_some() {
                    info!("Asleep again before plugging back: the displays stay out");
                }
                self.suspend();
                if let Some(waiter) = waiter {
                    if matches!(self.phase, Phase::Unplugging { .. }) {
                        self.waiters.push(waiter);
                    } else {
                        let _ = waiter.send(());
                    }
                }
            }
            Command::Resume => {
                if self.in_standby {
                    info!(
                        "A wake notice inside modern standby: the displays stay out until it ends"
                    );
                } else {
                    self.resume();
                }
            }
            Command::Standby {
                edge: Standby::Enter,
                ..
            } => {
                self.in_standby = true;
                if self.waking.take().is_some() {
                    info!("Back in modern standby before plugging back: the displays stay out");
                }
                if !matches!(self.phase, Phase::Unplugging { .. } | Phase::Asleep { .. }) {
                    self.entering.get_or_insert_with(Instant::now);
                }
            }
            Command::Standby {
                edge: Standby::Exit,
                at,
            } => {
                self.in_standby = false;
                if self.entering.take().is_some() {
                    info!("Standby ended at once: nothing to do");
                } else if at < self.slept_at {
                    info!("Passed over a standby exit logged before the sleep notice");
                } else {
                    self.resume();
                }
            }
            Command::Standby {
                edge: Standby::ExitToSleep,
                ..
            } => {
                self.in_standby = false;
                info!("Leaving standby to sleep, hibernate or shut down; the displays stay out");
            }
            Command::Unheard(gap) => self.unheard(gap),
            Command::Stop { unplug } => return ControlFlow::Break(unplug),
        }
        ControlFlow::Continue(())
    }

    /// The driver heard no ping in time, so its watchdog may be taking the
    /// displays out: what's there and what's recorded comes back after it.
    fn unheard(&mut self, gap: Duration) {
        let users = self.users();
        let mut saved = match &self.phase {
            Phase::Awake => &self.record | &users,
            Phase::Plugging { target, fillers } => target | &(&users - fillers),
            _ => return,
        };
        // Each display that goes is another change to wait out.
        saved.extend(self.losing.take().into_iter().flat_map(|it| it.saved));
        info!("Parsec VDD heard no ping for {:.1} s", gap.as_secs_f32());
        self.losing = Some(Losing {
            saved,
            left: self.known.len(),
            since: Instant::now(),
        });
    }

    fn suspend(&mut self) {
        let losing = self.losing.take();
        let saved = match &mut self.phase {
            Phase::Awake => {
                self.look(true);
                let mut saved = self.users();
                saved.extend(losing.into_iter().flat_map(|it| it.saved));
                saved
            }
            Phase::Plugging { target, .. } => mem::take(target),
            // Nothing is plugged by this worker yet, or it's out already.
            Phase::Opening { .. } | Phase::Unplugging { .. } | Phase::Asleep { .. } => return,
        };
        info!("Going to sleep: unplugging {}", list(self.known.keys()));
        self.phase = Phase::Unplugging { saved };
    }

    /// A wake: the displays come back once it has held for [`SETTLE_WAKE`].
    fn resume(&mut self) {
        if matches!(self.phase, Phase::Unplugging { .. } | Phase::Asleep { .. })
            && self.waking.is_none()
        {
            info!(
                "Woke: plugging back in {} s unless sleep comes again",
                SETTLE_WAKE.as_secs()
            );
            self.waking = Some(Instant::now());
        }
    }

    /// Plug back once the displays are out and the wake has held.
    fn settle_wake(&mut self) {
        if matches!(self.phase, Phase::Asleep { .. })
            && self
                .waking
                .is_some_and(|since| since.elapsed() >= SETTLE_WAKE)
        {
            self.waking = None;
            self.plug_back();
        }
    }

    fn plug_back(&mut self) {
        let saved = match &mut self.phase {
            Phase::Unplugging { saved } | Phase::Asleep { saved } => mem::take(saved),
            _ => return,
        };
        self.wake_waiters();
        info!("Woke: plugging back {}", list(&saved));
        self.shared.pinging.store(true, Ordering::Relaxed);
        self.fallback_after = Instant::now() + FALLBACK_GRACE;
        self.look(true);
        self.phase = Phase::Plugging {
            target: saved,
            fillers: BTreeSet::new(),
        };
    }

    /// One step; true when there's more to do right away.
    fn step(&mut self) -> bool {
        self.reload();
        self.check_driver();
        if self
            .entering
            .is_some_and(|since| since.elapsed() >= SETTLE_STANDBY)
        {
            self.entering = None;
            self.suspend();
        }
        self.settle_wake();
        match self.phase {
            Phase::Opening { .. } => self.open(),
            Phase::Plugging { .. } => self.plug(),
            Phase::Awake => self.keep(),
            Phase::Unplugging { .. } => self.unplug(),
            Phase::Asleep { .. } => false,
        }
    }

    fn reload(&mut self) {
        let stamp = settings::modified();
        if stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        let settings = Settings::load();
        if settings != self.settings {
            info!(
                "Settings: restore {}, fallback {}, driver {}",
                on(settings.restore),
                on(settings.fallback),
                settings.driver.map_or("not set", DriverKind::name)
            );
            self.settings = settings;
        }
    }

    /// A driver that stops answering went away, its displays with it: open
    /// it again, and bring them back.
    fn check_driver(&mut self) {
        if self.shared.failures.load(Ordering::Relaxed) < LOST_AFTER || self.shared.vdd().is_none()
        {
            return;
        }
        warn!("Parsec VDD stopped answering; its displays are gone");
        self.shared.set_vdd(None);
        self.fallback = None;
        self.losing = None;
        self.known.clear();
        self.phase = match mem::replace(&mut self.phase, Phase::Awake) {
            Phase::Awake if self.settings.restore => Phase::Opening {
                restore: self.record.clone(),
            },
            Phase::Awake => Phase::Opening {
                restore: BTreeSet::new(),
            },
            Phase::Plugging { target, .. } => Phase::Opening { restore: target },
            Phase::Opening { restore } => Phase::Opening { restore },
            Phase::Unplugging { saved } | Phase::Asleep { saved } => {
                self.shared.pinging.store(false, Ordering::Relaxed);
                self.wake_waiters();
                Phase::Asleep { saved }
            }
        };
    }

    fn open(&mut self) -> bool {
        if self.shared.vdd().is_none() {
            let state = pnp::device_status(HARDWARE_ID).state;
            if state != DeviceState::Ok {
                self.warn_once(format!("Parsec VDD isn't ready: {state}"));
                return false;
            }
            match Vdd::open() {
                Ok(vdd) => self.shared.set_vdd(Some(vdd)),
                Err(error) => {
                    self.warn_once(format!("Can't open Parsec VDD ({error})"));
                    return false;
                }
            }
            info!("Opened Parsec VDD");
            self.warned.clear();
        }
        self.shared.pinging.store(true, Ordering::Relaxed);
        self.fallback_after = Instant::now() + FALLBACK_GRACE;
        let restore = match &mut self.phase {
            Phase::Opening { restore } => mem::take(restore),
            _ => return false,
        };
        self.look(true);
        self.phase = if restore.is_empty() {
            Phase::Awake
        } else {
            info!("Bringing back displays {}", list(&restore));
            Phase::Plugging {
                target: restore,
                fillers: BTreeSet::new(),
            }
        };
        true
    }

    fn plug(&mut self) -> bool {
        let Some(vdd) = self.shared.vdd() else {
            if let Phase::Plugging { target, .. } = mem::replace(&mut self.phase, Phase::Awake) {
                self.phase = Phase::Opening { restore: target };
            }
            return true;
        };
        let Phase::Plugging { target, fillers } = &self.phase else {
            return false;
        };
        match plan_plug(target, &self.known, fillers) {
            Plug::Add if self.known.len() >= SLOTS as usize => {
                warn!("No index left");
                self.give_up_plugging();
                true
            }
            Plug::Add => match vdd.add() {
                Ok(index) => {
                    self.failures = 0;
                    self.added(index);
                    if let Phase::Plugging { target, fillers } = &mut self.phase
                        && !target.contains(&index)
                    {
                        fillers.insert(index);
                        info!("Plugged display {index}, on the way to a later index");
                    } else {
                        info!("Plugged display {index}");
                    }
                    true
                }
                Err(error) => {
                    self.failures += 1;
                    warn!("Plugging a display failed ({error})");
                    if self.failures >= TRIES {
                        self.failures = 0;
                        self.give_up_plugging();
                        return true;
                    }
                    false
                }
            },
            Plug::Remove(index) => {
                match vdd.remove(index) {
                    Ok(()) => {
                        info!("Unplugged display {index}, added on the way");
                        self.failures = 0;
                        self.gone(index);
                    }
                    Err(error) => {
                        warn!("Unplugging display {index} failed ({error})");
                        self.failures += 1;
                        self.look(true);
                        if !self.known.contains_key(&index) || self.failures >= TRIES {
                            self.failures = 0;
                        } else {
                            return true;
                        }
                    }
                }
                if let Phase::Plugging { fillers, .. } = &mut self.phase {
                    fillers.remove(&index);
                }
                true
            }
            Plug::Done => {
                info!("Displays back: {}", list(self.known.keys()));
                self.phase = Phase::Awake;
                true
            }
        }
    }

    /// Plugging can't reach its target: keep what's there of it, and take
    /// out the displays added on the way.
    fn give_up_plugging(&mut self) {
        let known = &self.known;
        if let Phase::Plugging { target, .. } = &mut self.phase {
            warn!(
                "Gave up bringing back {}",
                list(target.iter().filter(|index| !known.contains_key(index)))
            );
            target.retain(|index| known.contains_key(index));
        }
    }

    /// Awake: see what's there, record it, and run the fallback.
    fn keep(&mut self) -> bool {
        if !self.look(false) {
            return false;
        }
        if let Some(index) = self.fallback
            && !self.known.contains_key(&index)
        {
            info!("The fallback display {index} was removed");
            self.fallback = None;
        }
        match self.losing.as_mut().map(|it| it.look(self.known.len())) {
            Some(Loss::Unsure) => return false,
            Some(Loss::All) => return self.bring_back(),
            Some(Loss::Over) | None => self.losing = None,
        }
        self.record_users();
        self.run_fallback()
    }

    /// The watchdog took every display out, which is no one's choice.
    fn bring_back(&mut self) -> bool {
        let Some(Losing { saved, .. }) = self.losing.take() else {
            return false;
        };
        if self.lost_at.is_none_or(|at| at.elapsed() > LOSS_ROW) {
            self.losses = 0;
        }
        self.lost_at = Some(Instant::now());
        self.losses += 1;
        if self.losses > TRIES {
            warn!("Parsec VDD keeps missing the pings: leaving its displays out");
            return true;
        }
        warn!(
            "Parsec VDD took its displays out for it: bringing back {}",
            list(&saved)
        );
        self.phase = Phase::Plugging {
            target: saved,
            fillers: BTreeSet::new(),
        };
        true
    }

    /// Record the displays when a new set is seen twice in a row from a
    /// driver that answers: a driver going away takes its displays with it,
    /// and that's no one's choice.
    fn record_users(&mut self) {
        let users = self.users();
        if users == self.record {
            self.pending = None;
            return;
        }
        if self.pending.as_ref() != Some(&users) {
            self.pending = Some(users);
            return;
        }
        if !self.shared.vdd().is_some_and(|vdd| vdd.ping().is_ok()) {
            return;
        }
        self.pending = None;
        if let Some(folder) = &self.state {
            match settings::record(folder, &users) {
                Ok(()) => info!("Recorded displays {}", list(&users)),
                Err(error) => warn!("Can't record the displays ({error})"),
            }
        }
        self.record = users;
    }

    /// A display while no other monitor is connected, removed when one is.
    fn run_fallback(&mut self) -> bool {
        let wanted = self.settings.fallback && self.settings.driver != Some(DriverKind::Idd);
        let Some(vdd) = self.shared.vdd() else {
            return false;
        };
        let plan = plan_fallback(
            wanted,
            self.fallback,
            self.others,
            self.known.len(),
            Instant::now() >= self.fallback_after,
        );
        match plan {
            Fallback::Keep => false,
            Fallback::Remove(index) => {
                if wanted {
                    info!("A monitor is connected: removing the fallback display {index}");
                } else {
                    info!("The fallback is off: removing the fallback display {index}");
                }
                match vdd.remove(index) {
                    Ok(()) => self.gone(index),
                    // Still the fallback; tried again at a later look.
                    Err(error) => {
                        self.warn_once(format!("Removing display {index} failed ({error})"));
                        self.changed = Some(Instant::now());
                    }
                }
                true
            }
            Fallback::Add => match vdd.add() {
                Ok(index) => {
                    info!("No display is connected: added the fallback display {index}");
                    self.fallback = Some(index);
                    self.added(index);
                    true
                }
                Err(error) => {
                    self.warn_once(format!("Adding the fallback display failed ({error})"));
                    false
                }
            },
        }
    }

    fn unplug(&mut self) -> bool {
        if let (Some(index), Some(vdd)) = (newest(&self.known), self.shared.vdd()) {
            match vdd.remove(index) {
                Ok(()) => {
                    info!("Unplugged display {index}");
                    self.failures = 0;
                    self.gone(index);
                }
                // A remove the driver didn't finish, as across a sleep, is
                // lost and the display stays: the device tree says whether
                // it did. After a few failures in a row the rest is left to
                // the driver, which removes them once the pings stop.
                Err(error) => {
                    warn!("Unplugging display {index} failed ({error})");
                    self.failures += 1;
                    self.changed = Some(Instant::now());
                    if self.failures >= TRIES {
                        warn!("Leaving the rest to the driver");
                        self.failures = 0;
                        self.known.clear();
                    } else {
                        self.look(true);
                    }
                }
            }
            return true;
        }
        // All out, or the driver is gone and they with it.
        self.known.clear();
        self.fallback = None;
        let saved = match &mut self.phase {
            Phase::Unplugging { saved } => mem::take(saved),
            _ => return false,
        };
        info!("Unplugged; to plug back after: {}", list(&saved));
        self.phase = Phase::Asleep { saved };
        self.shared.pinging.store(false, Ordering::Relaxed);
        self.wake_waiters();
        true
    }

    /// Stopping: unplug first when asked.
    fn finish(&mut self, unplug: bool) {
        if unplug && matches!(self.phase, Phase::Awake | Phase::Plugging { .. }) {
            self.look(true);
            info!("Stopping: unplugging {}", list(self.known.keys()));
            self.phase = Phase::Unplugging {
                saved: BTreeSet::new(),
            };
        }
        if unplug {
            while matches!(self.phase, Phase::Unplugging { .. }) {
                self.unplug();
            }
        }
        self.wake_waiters();
    }

    /// See the device tree's monitors. The tree takes a moment to show an
    /// add or a remove, so this worker's own of the last moments count as
    /// done; unless `force`, it doesn't look at all in those moments. True
    /// when it looked.
    fn look(&mut self, force: bool) -> bool {
        let recent = self.changed.is_some_and(|at| at.elapsed() < SETTLE);
        if recent && !force {
            return false;
        }
        let mut seen = BTreeMap::new();
        self.others = 0;
        for monitor in display::present_monitors() {
            let index = monitor.address.wrapping_sub(INDEX_BASE);
            if monitor.monitor_id.eq_ignore_ascii_case(MONITOR_ID) && index < SLOTS {
                seen.insert(index, monitor.arrival);
            } else {
                self.others += 1;
            }
        }
        self.removed.retain(|_, at| at.elapsed() < SETTLE);
        for index in self.removed.keys() {
            seen.remove(index);
        }
        if recent {
            for (index, arrival) in &self.known {
                if *arrival == JUST_ADDED {
                    seen.entry(*index).or_insert(JUST_ADDED);
                }
            }
        }
        self.known = seen;
        true
    }

    /// An add answered `index`.
    fn added(&mut self, index: u32) {
        learn_add(&mut self.known, index);
        self.removed.remove(&index);
        self.changed = Some(Instant::now());
    }

    /// The display at `index` was removed.
    fn gone(&mut self, index: u32) {
        self.known.remove(&index);
        self.removed.insert(index, Instant::now());
        self.changed = Some(Instant::now());
        if self.fallback == Some(index) {
            self.fallback = None;
        }
    }

    /// The displays to bring back: every one but the fallback.
    fn users(&self) -> BTreeSet<u32> {
        self.known
            .keys()
            .copied()
            .filter(|index| Some(*index) != self.fallback)
            .collect()
    }

    fn wake_waiters(&mut self) {
        for waiter in self.waiters.drain(..) {
            let _ = waiter.send(());
        }
    }

    fn warn_once(&mut self, message: String) {
        if message != self.warned {
            warn!("{message}");
            self.warned = message;
        }
    }
}

/// What plugging does next.
#[derive(Debug, PartialEq, Eq)]
enum Plug {
    Add,
    Remove(u32),
    Done,
}

/// Toward `target`, with `present` there and `fillers` added on the way:
/// add until every index of `target` is there, then take the fillers out.
fn plan_plug(
    target: &BTreeSet<u32>,
    present: &BTreeMap<u32, u64>,
    fillers: &BTreeSet<u32>,
) -> Plug {
    if !target.iter().all(|index| present.contains_key(index)) {
        Plug::Add
    } else if let Some(index) = fillers.last() {
        Plug::Remove(*index)
    } else {
        Plug::Done
    }
}

/// What an add that answered `index` shows: the driver gives the lowest
/// free index, so every index below it is taken, by anyone's displays.
fn learn_add(known: &mut BTreeMap<u32, u64>, index: u32) {
    for taken in 0..index {
        known.entry(taken).or_insert(0);
    }
    known.insert(index, JUST_ADDED);
}

/// What the fallback does next.
#[derive(Debug, PartialEq, Eq)]
enum Fallback {
    Keep,
    Add,
    Remove(u32),
}

/// The fallback display, as v1 ran it: added while it's `wanted` and there's
/// no display of any kind, physical or virtual; removed, and only it, once
/// another monitor is connected or it's no longer wanted.
fn plan_fallback(
    wanted: bool,
    fallback: Option<u32>,
    others: usize,
    parsec: usize,
    grace_over: bool,
) -> Fallback {
    match fallback {
        Some(index) if !wanted || others > 0 => Fallback::Remove(index),
        Some(_) => Fallback::Keep,
        None if wanted && others == 0 && parsec == 0 && grace_over => Fallback::Add,
        None => Fallback::Keep,
    }
}

/// The display to unplug next: the one that arrived last, the higher index
/// first among equals.
fn newest(present: &BTreeMap<u32, u64>) -> Option<u32> {
    present
        .iter()
        .max_by_key(|(index, arrival)| (**arrival, **index))
        .map(|(index, _)| *index)
}

fn on(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn list<'a>(indices: impl IntoIterator<Item = &'a u32>) -> String {
    let text = indices
        .into_iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if text.is_empty() { "none".into() } else { text }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{Fallback, JUST_ADDED, Plug, learn_add, newest, plan_fallback, plan_plug};

    /// Run plugging to its end as the worker does, against a driver that
    /// holds `driver` while the worker believes `known`: the adds and
    /// removes made, and what the driver holds after.
    fn plug_against(target: &[u32], driver: &[u32], known: &[u32]) -> (Vec<String>, BTreeSet<u32>) {
        let target: BTreeSet<u32> = target.iter().copied().collect();
        let mut driver: BTreeSet<u32> = driver.iter().copied().collect();
        let mut known: BTreeMap<u32, u64> = known.iter().map(|index| (*index, 1)).collect();
        let mut fillers = BTreeSet::new();
        let mut steps = Vec::new();
        for _ in 0..40 {
            match plan_plug(&target, &known, &fillers) {
                Plug::Add => {
                    let index = (0..).find(|index| !driver.contains(index)).unwrap();
                    driver.insert(index);
                    learn_add(&mut known, index);
                    if !target.contains(&index) {
                        fillers.insert(index);
                    }
                    steps.push(format!("+{index}"));
                }
                Plug::Remove(index) => {
                    fillers.remove(&index);
                    driver.remove(&index);
                    known.remove(&index);
                    steps.push(format!("-{index}"));
                }
                Plug::Done => return (steps, driver),
            }
        }
        panic!("plugging never ended: {steps:?}");
    }

    fn plug(target: &[u32], present: &[u32]) -> (Vec<String>, BTreeSet<u32>) {
        plug_against(target, present, present)
    }

    /// A remove lost across a sleep left display 0 while the worker took it
    /// for gone: the first add answers 1, which shows 0 is there.
    #[test]
    fn learns_from_each_add_what_is_taken() {
        let (steps, driver) = plug_against(&[0, 1, 2], &[0], &[]);
        assert_eq!(steps, ["+1", "+2"]);
        assert_eq!(driver, [0, 1, 2].into_iter().collect());
        // And the other way: one it took for there is free.
        let (steps, driver) = plug_against(&[0, 1], &[], &[0]);
        assert_eq!(steps, ["+0", "+1"]);
        assert_eq!(driver, [0, 1].into_iter().collect());
    }

    #[test]
    fn plugs_back_in_index_order() {
        let (steps, present) = plug(&[0, 1, 2], &[]);
        assert_eq!(steps, ["+0", "+1", "+2"]);
        assert_eq!(present, [0, 1, 2].into_iter().collect());
    }

    #[test]
    fn plugs_back_past_a_gap() {
        let (steps, present) = plug(&[0, 2], &[]);
        assert_eq!(steps, ["+0", "+1", "+2", "-1"]);
        assert_eq!(present, [0, 2].into_iter().collect());
    }

    #[test]
    fn plugs_only_whats_missing() {
        let (steps, present) = plug(&[0, 1], &[1]);
        assert_eq!(steps, ["+0"]);
        assert_eq!(present, [0, 1].into_iter().collect());
        // A display someone else has stays.
        let (steps, present) = plug(&[0], &[0, 3]);
        assert!(steps.is_empty());
        assert_eq!(present, [0, 3].into_iter().collect());
    }

    #[test]
    fn falls_back_only_with_no_display_at_all() {
        // wanted, ours, other monitors, Parsec displays, grace over
        assert_eq!(plan_fallback(true, None, 0, 0, true), Fallback::Add);
        assert_eq!(plan_fallback(true, None, 0, 0, false), Fallback::Keep);
        assert_eq!(plan_fallback(true, None, 1, 0, true), Fallback::Keep);
        // A Parsec display someone added or restored is a display.
        assert_eq!(plan_fallback(true, None, 0, 1, true), Fallback::Keep);
        assert_eq!(plan_fallback(false, None, 0, 0, true), Fallback::Keep);
    }

    #[test]
    fn removes_only_its_own_fallback() {
        assert_eq!(
            plan_fallback(true, Some(2), 1, 3, true),
            Fallback::Remove(2)
        );
        assert_eq!(
            plan_fallback(false, Some(2), 0, 1, true),
            Fallback::Remove(2)
        );
        assert_eq!(plan_fallback(true, Some(2), 0, 1, true), Fallback::Keep);
    }

    fn asleep() -> super::Worker {
        let (_commands, inbox) = std::sync::mpsc::channel();
        let mut worker = super::Worker::new(super::Options::default(), inbox);
        worker.phase = super::Phase::Asleep {
            saved: [0, 1].into_iter().collect(),
        };
        worker
    }

    /// Windows leaves modern standby to hibernate, and the System log's
    /// word of it can come after the sleep notice.
    #[test]
    fn passes_over_a_standby_exit_logged_before_the_sleep_notice() {
        use super::{Command, Phase, Standby, standby};
        let mut worker = asleep();
        let logged = standby::system_time().saturating_sub(10_000);
        let _ = worker.handle(Command::Suspend(None));
        let _ = worker.handle(Command::Standby {
            edge: Standby::Exit,
            at: logged,
        });
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
        let _ = worker.handle(Command::Standby {
            edge: Standby::Exit,
            at: standby::system_time() + 10_000,
        });
        assert!(worker.waking.is_some());
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Plugging { ref target, .. } if target.len() == 2));
    }

    /// The wake as if it had held for long enough.
    fn held(worker: &mut super::Worker) {
        worker.waking = worker
            .waking
            .map(|_| std::time::Instant::now() - super::SETTLE_WAKE);
        worker.settle_wake();
    }

    #[test]
    fn plugs_back_once_a_wake_holds() {
        use super::{Command, Phase};
        let mut worker = asleep();
        let _ = worker.handle(Command::Resume);
        worker.settle_wake();
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Plugging { ref target, .. } if target.len() == 2));
    }

    /// Windows 10 sends a wake notice inside modern standby that nothing
    /// follows for a minute: the displays wait for standby's end.
    #[test]
    fn a_wake_notice_inside_standby_waits_for_its_end() {
        use super::{Command, Phase, Standby, standby};
        let mut worker = asleep();
        let _ = worker.handle(Command::Standby {
            edge: Standby::Enter,
            at: standby::system_time(),
        });
        let _ = worker.handle(Command::Resume);
        assert!(worker.waking.is_none());
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
        let _ = worker.handle(Command::Standby {
            edge: Standby::Exit,
            at: standby::system_time() + 10_000,
        });
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Plugging { .. }));
    }

    /// Windows 10 leaves modern standby and enters it again 1 ms later.
    #[test]
    fn standby_again_cancels_a_plug_back() {
        use super::{Command, Phase, Standby, standby};
        let mut worker = asleep();
        let _ = worker.handle(Command::Resume);
        assert!(worker.waking.is_some());
        let _ = worker.handle(Command::Standby {
            edge: Standby::Enter,
            at: standby::system_time(),
        });
        assert!(worker.waking.is_none());
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
    }

    /// Windows 10 in modern standby: a wake notice, then a new sleep notice
    /// 47 ms after it.
    #[test]
    fn a_sleep_right_after_a_wake_keeps_the_displays_out() {
        use super::{Command, Phase};
        let mut worker = asleep();
        let _ = worker.handle(Command::Resume);
        let (done, answered) = std::sync::mpsc::sync_channel(1);
        let _ = worker.handle(Command::Suspend(Some(done)));
        assert!(worker.waking.is_none());
        // Answered at once: the displays never came back.
        assert!(answered.try_recv().is_ok());
        held(&mut worker);
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
    }

    #[test]
    fn stays_out_when_standby_ends_only_to_sleep() {
        use super::{Command, Phase, Standby, standby};
        let mut worker = asleep();
        let _ = worker.handle(Command::Standby {
            edge: Standby::ExitToSleep,
            at: standby::system_time(),
        });
        assert!(matches!(worker.phase, Phase::Asleep { .. }));
    }

    #[test]
    fn a_standby_that_ends_at_once_changes_nothing() {
        use super::{Command, Phase, Standby, standby};
        let mut worker = asleep();
        worker.phase = Phase::Awake;
        let _ = worker.handle(Command::Standby {
            edge: Standby::Enter,
            at: standby::system_time(),
        });
        assert!(worker.entering.is_some());
        let _ = worker.handle(Command::Standby {
            edge: Standby::Exit,
            at: standby::system_time(),
        });
        assert!(worker.entering.is_none());
        assert!(matches!(worker.phase, Phase::Awake));
    }

    fn awake(record: &[u32], known: &[u32]) -> super::Worker {
        let mut worker = asleep();
        worker.phase = super::Phase::Awake;
        worker.record = record.iter().copied().collect();
        worker.known = known.iter().map(|index| (*index, 1)).collect();
        worker
    }

    const GAP: std::time::Duration = std::time::Duration::from_millis(1300);

    /// Display 1 was just added and isn't recorded yet. The driver takes 0,
    /// then, 3 s later, 1.
    #[test]
    fn brings_back_what_the_driver_takes_out_for_want_of_pings() {
        use super::{Command, Loss, Phase};
        let mut worker = awake(&[0], &[0, 1]);
        let _ = worker.handle(Command::Unheard(GAP));
        let losing = worker.losing.as_mut().unwrap();
        assert_eq!(losing.look(2), Loss::Unsure);
        assert_eq!(losing.look(1), Loss::Unsure);
        // That made another gap, with only display 1 left.
        worker.known.remove(&0);
        worker.record.clear();
        let _ = worker.handle(Command::Unheard(GAP));
        assert_eq!(worker.losing.as_mut().unwrap().look(0), Loss::All);
        assert!(worker.bring_back());
        assert!(
            matches!(worker.phase, Phase::Plugging { ref target, .. } if target.iter().eq(&[0, 1]))
        );
        assert!(worker.losing.is_none());
    }

    #[test]
    fn takes_a_gap_for_harmless_when_nothing_goes() {
        use super::{Command, Loss, TAKING};
        let mut worker = awake(&[0, 1], &[0, 1]);
        let _ = worker.handle(Command::Unheard(GAP));
        let losing = worker.losing.as_mut().unwrap();
        losing.since -= TAKING;
        assert_eq!(losing.look(2), Loss::Over);
        // One went just now: more may follow.
        assert_eq!(losing.look(1), Loss::Unsure);
        losing.since -= TAKING;
        assert_eq!(losing.look(1), Loss::Over);
    }

    #[test]
    fn a_gap_matters_only_while_the_displays_are_in() {
        use super::{Command, Phase};
        let mut worker = asleep();
        let _ = worker.handle(Command::Unheard(GAP));
        assert!(worker.losing.is_none());
        // On the way to display 2 a filler is at 1.
        worker.phase = Phase::Plugging {
            target: [0, 2].into_iter().collect(),
            fillers: [1].into_iter().collect(),
        };
        worker.known = [(0, 1), (1, JUST_ADDED)].into_iter().collect();
        let _ = worker.handle(Command::Unheard(GAP));
        assert!(worker.losing.as_ref().unwrap().saved.iter().eq(&[0, 2]));
        // Sleep first: they come back after it.
        let mut worker = awake(&[0, 1], &[0, 1]);
        let _ = worker.handle(Command::Unheard(GAP));
        worker.suspend();
        assert!(worker.losing.is_none());
        assert!(
            matches!(worker.phase, Phase::Unplugging { ref saved } if saved.is_superset(&[0, 1].into()))
        );
    }

    #[test]
    fn gives_up_on_a_driver_that_keeps_missing_the_pings() {
        use super::{Command, Phase, TRIES};
        let mut worker = awake(&[0], &[0]);
        for _ in 0..TRIES {
            let _ = worker.handle(Command::Unheard(GAP));
            assert!(worker.bring_back());
            assert!(matches!(worker.phase, Phase::Plugging { .. }));
            worker.phase = Phase::Awake;
        }
        let _ = worker.handle(Command::Unheard(GAP));
        assert!(worker.bring_back());
        assert!(matches!(worker.phase, Phase::Awake));
        // Long after, it's a new row.
        worker.lost_at = worker.lost_at.map(|at| at - super::LOSS_ROW * 2);
        let _ = worker.handle(Command::Unheard(GAP));
        assert!(worker.bring_back());
        assert!(matches!(worker.phase, Phase::Plugging { .. }));
    }

    #[test]
    fn unplugs_the_newest_first() {
        let present: BTreeMap<u32, u64> = [(0, 10), (1, 30), (2, 20)].into_iter().collect();
        assert_eq!(newest(&present), Some(1));
        // One just added, not yet in the device tree, is the newest.
        let present: BTreeMap<u32, u64> = [(0, 10), (1, JUST_ADDED)].into_iter().collect();
        assert_eq!(newest(&present), Some(1));
        // Equal arrivals: the higher index.
        let present: BTreeMap<u32, u64> = [(0, 0), (3, 0)].into_iter().collect();
        assert_eq!(newest(&present), Some(3));
        assert_eq!(newest(&BTreeMap::new()), None);
    }
}
