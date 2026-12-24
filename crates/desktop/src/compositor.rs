//! What there is to ask of a desktop's compositor, whichever it is.

use std::fmt::Debug;
use std::os::fd::AsFd;

use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_hyprland::{Hyprland, Scale};
use vdd_kwin::KWin;
use vdd_mutter::Mutter;
use vdd_session::{Fault, Picture, folders};

use crate::Offer;
use crate::gnome::Gnome;
use crate::hyprland::Hypr;
use crate::kde::Kde;
use crate::keeper::Pace;

/// What happened on the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    /// A monitor or a display came, went or changed.
    Changed,
    /// A person ended this display with what the desktop has for that.
    Ended(u32),
    /// The desktop took this display away for a while.
    TakenAway(u32),
    /// It may take displays again, where it did not before.
    Open,
}

/// Why a desktop isn't asked for a scale.
pub(crate) const ELSEWHERE: &str = "This desktop has the scale in its own display settings.";

/// A display that is to be there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct New<'a> {
    pub number: u32,
    /// What people see it as.
    pub shown: &'a str,
    pub mode: Mode,
}

/// A compositor with its virtual displays. What keeps them has them by their
/// numbers, what only looks at them by their outputs' names.
pub(crate) trait Compositor: AsFd + Debug + Send {
    fn driver(&self) -> DriverKind;

    fn version(&self) -> Option<String>;

    /// Our displays, by number: none where only what keeps them can tell which
    /// are ours.
    fn displays(&mut self) -> Result<Option<Vec<VirtualDisplay>>, Fault>;

    /// Our displays that are there, by number, on a desktop that has them
    /// outlive the program that added them. [`Self::add`] takes one over.
    fn lasting(&self) -> Vec<u32> {
        Vec::new()
    }

    /// The modes to pick from for a display: none where it's gone.
    fn offer(&self, output: &str) -> Option<Offer>;

    /// A picture of what a display shows, without the pointer.
    fn capture(&mut self, output: &str) -> Result<Picture, Fault>;

    /// Whether it lets us add displays. It may say so only to a program that
    /// connects.
    fn may_add(&self) -> bool;

    /// Whether display `number` is there, be it another program's.
    fn has(&self, number: u32) -> bool;

    /// Whether display `number` is one that was added here, and neither
    /// removed nor taken away.
    fn holds(&self, number: u32) -> bool;

    /// The mode a display has now, where it's there.
    fn mode(&self, number: u32) -> Option<Mode>;

    /// How many monitors and displays there are beside display `but`.
    fn others(&self, but: Option<u32>) -> usize;

    /// Add display `number`, which people see as `shown`, at `mode`, else at
    /// the one it had the last time.
    fn add(&mut self, number: u32, shown: &str, mode: Option<Mode>) -> Result<(), Fault>;

    /// Add displays where the desktop has just begun, or is back: what came of
    /// each.
    fn add_all(&mut self, displays: &[New<'_>]) -> Vec<Result<(), Fault>> {
        let each = displays.iter();
        each.map(|one| self.add(one.number, one.shown, Some(one.mode)))
            .collect()
    }

    /// Remove a display of ours. It's on its way out even where this fails.
    fn remove(&mut self, number: u32) -> Result<(), Fault>;

    /// Remove displays of ours, likewise.
    fn remove_all(&mut self, numbers: &[u32]) -> Result<(), Fault> {
        let mut removed = Ok(());
        for number in numbers {
            removed = removed.and(self.remove(*number));
        }
        removed
    }

    /// Have a new display in the place of one of ours. Where this fails, the
    /// one before may be gone ([`Self::holds`]).
    fn replace(&mut self, by: New<'_>) -> Result<(), Fault> {
        self.remove(by.number)?;
        self.add(by.number, by.shown, Some(by.mode))
    }

    /// Turn a display on that a person turned off.
    fn turn_on(&mut self, number: u32) -> Result<(), Fault>;

    /// Set a display to a mode: false where only a new one could have it.
    fn set_mode(&mut self, number: u32, mode: Mode) -> Result<bool, Fault>;

    /// Have a display at the scale nearest to this one that it takes: that one.
    /// Most desktops have it in their own settings, and leave it to them.
    fn set_scale(&mut self, _: u32, _: Scale) -> Result<Scale, Fault> {
        Err(Fault::Refused(ELSEWHERE.into()))
    }

    fn turn(&mut self, number: u32, to: Orientation) -> Result<(), Fault>;

    fn make_primary(&mut self, number: u32) -> Result<(), Fault>;

    /// Hear what others changed, before acting on it.
    fn refresh(&mut self) -> Result<(), Fault>;

    /// Read what it has to say, once [`vdd_session::wait`] says there is
    /// something.
    fn read(&mut self) -> Result<(), Fault>;

    /// Take in what it said beside its answers.
    fn catch_up(&mut self) -> Result<(), Fault>;

    /// What happened since this was last asked, in its order.
    fn take_events(&mut self) -> Vec<Event>;
}

/// Connect to the compositor of this session: none where it's no desktop that
/// has virtual displays for us.
pub(crate) fn connect(pace: Pace) -> Result<Option<Box<dyn Compositor>>, Fault> {
    let over = |hyprland| {
        Ok(Some(
            Box::new(Hypr::over(hyprland, folders::state())) as Box<_>
        ))
    };
    // In a window of another desktop it has that one's bus.
    if let Some(hyprland) = Hyprland::named() {
        return over(hyprland);
    }
    let kwin = KWin::connect();
    if let Ok(Some(kwin)) = kwin {
        return Ok(Some(Box::new(Kde::over(kwin, pace.seen))));
    }
    let mutter = Mutter::connect();
    if let Ok(Some(mutter)) = mutter {
        let gnome = Gnome::over(mutter, folders::state(), pace.calm)?;
        return Ok(Some(Box::new(gnome)));
    }
    if let Some(hyprland) = Hyprland::found() {
        return over(hyprland);
    }
    mutter?;
    // That there is no desktop at all is another matter.
    kwin.map(|_| None)
}
