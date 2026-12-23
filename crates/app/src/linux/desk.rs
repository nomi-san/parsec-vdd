//! The app beside its window: a thread that has the tray, hears another start
//! of the app, keeps the screen on, and tells when the desktop's displays
//! change.

use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use log::{info, warn};
use vdd_desktop::Watch;
use vdd_session::Picture;
use vdd_session::bus::{self, Bus, Fault, In, Message, Out, Peer, Value};
use vdd_session::menu::Entry;
use vdd_session::tray::{Heard, Tray};

use super::APP;
use super::menus::TrayPick;

/// Where desktops ask an app to come to the front.
const SELF: Peer<'static> = Peer {
    name: APP,
    path: "/io/github/nomi_san/ParsecDisplay",
    interface: "org.freedesktop.Application",
};
const NOTIFICATIONS: Peer<'static> = Peer {
    name: "org.freedesktop.Notifications",
    path: "/org/freedesktop/Notifications",
    interface: "org.freedesktop.Notifications",
};
/// Its signal that the person clicked on a note or its button.
const TAKEN: &str = "ActionInvoked";
const SCREEN: Peer<'static> = Peer {
    name: "org.freedesktop.ScreenSaver",
    path: "/org/freedesktop/ScreenSaver",
    interface: "org.freedesktop.ScreenSaver",
};

const WITHIN: Duration = Duration::from_secs(5);
/// How often to look for the desktop while there is none.
const LOOK: Duration = Duration::from_secs(1);

/// What the thread tells the app.
#[derive(Debug)]
pub enum News {
    /// The window is wanted. The token lets it come to the front.
    Show {
        token: Option<String>,
    },
    Tray(TrayPick),
    /// Whether the app's icon is in a tray now.
    InTray(bool),
    /// Displays came, went or changed, or the desktop itself did.
    Changed,
    /// The person took what an [`Order::Offer`] offered.
    Taken,
    /// The session is over.
    Gone,
}

/// What the app asks of the thread.
#[derive(Debug)]
pub enum Order {
    /// The tray's menu, from now on.
    Menu(Vec<Entry<TrayPick>>),
    /// Tell the person, while there's no window to.
    Say(String),
    /// The same with something to do about it, and what its button says.
    Offer(String, String),
    KeepScreenOn(bool),
}

/// Be this session's app. None when another is already, which was asked to
/// show its window.
pub fn claim(token: Option<&str>) -> Result<Option<Bus>, Fault> {
    let mut bus = Bus::open()?;
    if bus.own(APP)? {
        return Ok(Some(bus));
    }
    let mut platform = Out::default();
    platform.array("{sv}", |data| {
        if let Some(token) = token {
            data.entry(|entry| {
                entry.string("activation-token").value(Value::Text(token));
            });
        }
    });
    bus.call(SELF, "Activate", &platform, WITHIN)?;
    Ok(None)
}

/// The thread, as the app has it.
#[derive(Debug)]
pub struct Desk {
    orders: Sender<Order>,
    /// Wakes the thread to an order.
    bell: UnixStream,
}

impl Desk {
    pub fn start(
        bus: Bus,
        title: &str,
        icon: Vec<Picture>,
        tell: impl Fn(News) + Send + 'static,
    ) -> io::Result<Self> {
        let (bell, heard) = UnixStream::pair()?;
        heard.set_nonblocking(true)?;
        let (orders, taken) = mpsc::channel();
        let mut worker = Worker {
            bus,
            tray: Tray::new(APP, title, icon),
            orders: taken,
            bell: heard,
            displays: None,
            inhibition: None,
            offered: None,
            tell,
        };
        thread::Builder::new().name("desk".into()).spawn(move || {
            if let Err(fault) = worker.run() {
                info!("The session's bus is gone: {fault}");
            }
            (worker.tell)(News::Gone);
        })?;
        Ok(Self { orders, bell })
    }

    pub fn ask(&self, order: Order) {
        if self.orders.send(order).is_ok() {
            let _ = (&self.bell).write(&[0]);
        }
    }
}

struct Worker<T> {
    bus: Bus,
    tray: Tray<TrayPick>,
    orders: Receiver<Order>,
    bell: UnixStream,
    displays: Option<Watch>,
    /// What lets the screen go again.
    inhibition: Option<u32>,
    /// The note that offers something.
    offered: Option<u32>,
    tell: T,
}

impl<T: Fn(News)> Worker<T> {
    fn run(&mut self) -> Result<(), Fault> {
        let placed = self.tray.register(&mut self.bus)?;
        if !placed {
            info!("This desktop has no tray now");
        }
        (self.tell)(News::InTray(placed));
        loop {
            // Before the wait: what came with an answer, no wait tells of.
            while let Ok(order) = self.orders.try_recv() {
                self.obey(order)?;
            }
            while let Some(message) = self.bus.take()? {
                self.hear(&message)?;
            }
            self.watch();
            let sockets = [self.bus.as_fd(), self.bell.as_fd()];
            let ready = match &self.displays {
                Some(displays) => {
                    let [bus, bell] = sockets;
                    vdd_session::wait([bus, bell, displays.as_fd()], None)
                }
                None => {
                    vdd_session::wait(sockets, Some(LOOK)).map(|[bus, bell]| [bus, bell, false])
                }
            }
            .map_err(|error| Fault::Lost(error.to_string()))?;
            if ready[0] {
                self.bus.read()?;
            }
            if ready[1] {
                let mut rings = [0; 64];
                // The app is gone, and this thread with it.
                if let Ok(0) = self.bell.read(&mut rings) {
                    return Ok(());
                }
            }
            if ready[2]
                && let Some(displays) = &mut self.displays
                && let Err(fault) = displays.read()
            {
                warn!("{fault}");
                self.displays = None;
                (self.tell)(News::Changed);
            }
        }
    }

    /// Follow the desktop's displays, and the desktop itself: KWin restarts by
    /// itself after a crash.
    fn watch(&mut self) {
        let changed = match &mut self.displays {
            Some(displays) => displays.changed().unwrap_or(true),
            None => {
                self.displays = Watch::open().ok();
                self.displays.is_some()
            }
        };
        if changed {
            (self.tell)(News::Changed);
        }
    }

    fn hear(&mut self, message: &Message) -> Result<(), Fault> {
        match self.tray.take(&mut self.bus, message)? {
            Heard::Answered => return Ok(()),
            Heard::Placed(placed) => {
                (self.tell)(News::InTray(placed));
                return Ok(());
            }
            Heard::Opened { token } => {
                (self.tell)(News::Show { token });
                return Ok(());
            }
            Heard::Picked(pick) => {
                (self.tell)(News::Tray(pick));
                return Ok(());
            }
            Heard::Other => {}
        }
        if !message.is_call() {
            // Its button, or the note itself: it has one thing to offer.
            if message.is(NOTIFICATIONS.interface, TAKEN) {
                let note = In::new(&message.body).u32();
                if note.is_some() && note == self.offered {
                    self.offered = None;
                    (self.tell)(News::Taken);
                }
            }
            return Ok(());
        }
        if !message.is(SELF.interface, "Activate") {
            let why = "ParsecDisplay has no such method.";
            return self.bus.refuse(message, bus::UNKNOWN_METHOD, why);
        }
        let platform = In::new(&message.body).dictionary();
        let token = platform.iter().find_map(|(key, value)| match value {
            Value::Text(token) if *key == "activation-token" => Some((*token).to_string()),
            _ => None,
        });
        (self.tell)(News::Show { token });
        self.bus.answer(message, &Out::default())
    }

    /// Have the desktop show the person something, with a button if one is
    /// given: the note's number, unless there is nothing that shows any.
    fn note(&mut self, words: &str, button: Option<&str>) -> Result<Option<u32>, Fault> {
        let mut note = Out::default();
        note.string("ParsecDisplay").u32(0).string("video-display");
        note.string("ParsecDisplay").string(words);
        note.array("s", |actions| {
            // A click on the note itself does the same.
            for action in button.iter().flat_map(|_| ["default", "take"]) {
                actions.string(action).string(button.unwrap_or_default());
            }
        });
        note.array("{sv}", |_| {}).i32(-1);
        match self.bus.call(NOTIFICATIONS, "Notify", &note, WITHIN) {
            Ok(answer) => Ok(In::new(&answer).u32()),
            refused => told(refused, "tell the person").map(|()| None),
        }
    }

    fn obey(&mut self, order: Order) -> Result<(), Fault> {
        match order {
            Order::Menu(menu) => self.tray.show(&mut self.bus, menu),
            Order::Say(words) => self.note(&words, None).map(drop),
            Order::Offer(words, button) => {
                self.bus.listen(&format!(
                    "type='signal',interface='{}',member='{TAKEN}'",
                    NOTIFICATIONS.interface
                ))?;
                self.offered = self.note(&words, Some(&button))?;
                Ok(())
            }
            Order::KeepScreenOn(on) => {
                let was = self.inhibition.take();
                if on {
                    let mut why = Out::default();
                    why.string("ParsecDisplay").string("Keep screen on");
                    match self.bus.call(SCREEN, "Inhibit", &why, WITHIN) {
                        Ok(answer) => self.inhibition = In::new(&answer).u32(),
                        refused => told(refused, "keep the screen on")?,
                    }
                }
                let Some(was) = was else {
                    return Ok(());
                };
                let mut cookie = Out::default();
                cookie.u32(was);
                told(
                    self.bus.call(SCREEN, "UnInhibit", &cookie, WITHIN),
                    "let the screen go",
                )
            }
        }
    }
}

/// What a desktop doesn't do for us is no reason to end; a bus that is gone
/// is.
fn told(answer: Result<Vec<u8>, Fault>, what: &str) -> Result<(), Fault> {
    match answer {
        Ok(_) => Ok(()),
        Err(Fault::Refused { text, .. }) => {
            warn!("Can't {what}: {text}");
            Ok(())
        }
        Err(lost) => Err(lost),
    }
}
