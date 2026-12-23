//! What there is to ask of a desktop's compositor, whichever it is.

use std::fmt::Debug;
use std::os::fd::AsFd;

use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_kwin::KWin;
use vdd_mutter::Mutter;
use vdd_session::{Fault, Picture, folders};

use crate::Offer;
use crate::gnome::Gnome;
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

/// A compositor with its virtual displays. What keeps them has them by their
/// numbers, what only looks at them by their outputs' names.
pub(crate) trait Compositor: AsFd + Debug + Send {
    fn driver(&self) -> DriverKind;

    fn version(&self) -> Option<String>;

    /// Our displays, by number: none where only what keeps them can tell which
    /// are ours.
    fn displays(&mut self) -> Result<Option<Vec<VirtualDisplay>>, Fault>;

    /// The modes to pick from for a display: none where it's gone.
    fn offer(&self, output: &str) -> Option<Offer>;

    /// A picture of what a display shows, without the pointer.
    fn capture(&mut self, output: &str) -> Result<Picture, Fault>;

    /// Whether it lets us add displays. It may say so only to a program that
    /// connects.
    fn may_add(&self) -> bool;

    /// Whether display `number` is there, be it another program's.
    fn has(&self, number: u32) -> bool;

    /// The mode a display has now, where it's there.
    fn mode(&self, number: u32) -> Option<Mode>;

    /// How many monitors and displays there are beside display `but`.
    fn others(&self, but: Option<u32>) -> usize;

    /// Add display `number`, which people see as `shown`, at `mode`, else at
    /// the one it had the last time.
    fn add(&mut self, number: u32, shown: &str, mode: Option<Mode>) -> Result<(), Fault>;

    /// Remove a display of ours. It's on its way out even where this fails.
    fn remove(&mut self, number: u32) -> Result<(), Fault>;

    /// Turn a display on that a person turned off.
    fn turn_on(&mut self, number: u32) -> Result<(), Fault>;

    /// Set a display to a mode: false where only a new one could have it.
    fn set_mode(&mut self, number: u32, mode: Mode) -> Result<bool, Fault>;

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

/// Connect to the compositor of this session.
pub(crate) fn connect(pace: Pace) -> Result<Box<dyn Compositor>, Fault> {
    let kwin = match KWin::connect() {
        Ok(Some(kwin)) => return Ok(Box::new(Kde::over(kwin, pace.seen))),
        Ok(None) => None,
        Err(fault) => Some(fault),
    };
    if let Some(mutter) = Mutter::connect()? {
        return Ok(Box::new(Gnome::over(mutter, folders::state())?));
    }
    Err(kwin.unwrap_or_else(|| {
        Fault::Refused(
            "This desktop has no virtual displays for vdd: KDE Plasma 6.3 or newer has, and \
             GNOME 50 or newer, both on Wayland."
                .into(),
        )
    }))
}
