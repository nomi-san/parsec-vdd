//! An icon in the desktop's tray, with a menu.
//!
//! The panel draws both. The app only describes them, as two objects on the
//! session's bus: the item (`org.kde.StatusNotifierItem`), which the panel
//! reads, and its menu (`com.canonical.dbusmenu`), which the panel asks for
//! as it opens it. KDE's panel knows both, and so do most others; GNOME's
//! does with an extension. Where none does, the item waits for one.

use std::time::Duration;

use crate::Picture;
use crate::bus::{self, Bus, DAEMON, Fault, In, Message, Out, Peer, Value};
use crate::menu::Entry;

/// Who keeps the list of items for the panels.
const WATCHER: Peer<'static> = Peer {
    name: "org.kde.StatusNotifierWatcher",
    path: "/StatusNotifierWatcher",
    interface: "org.kde.StatusNotifierWatcher",
};
const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/MenuBar";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const PEER: &str = "org.freedesktop.DBus.Peer";

const WITHIN: Duration = Duration::from_secs(5);

/// The menu's own number, and the first of the entries' that nobody picks.
/// Those are numbered by their place, and what can be picked by what it is, so
/// that a click on a menu that changed meanwhile never means another entry.
const ROOT: i32 = 0;
const PLACES: i32 = 1 << 20;

/// What a message to the tray comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard<P> {
    /// It isn't for the tray.
    Other,
    /// It's answered, and that's all.
    Answered,
    /// The tray came, and whether the icon is in it now, or it went.
    Placed(bool),
    /// The icon was clicked. The token lets a window of ours come to the
    /// front.
    Opened { token: Option<String> },
    /// An entry of the menu was picked.
    Picked(P),
}

#[derive(Debug)]
pub struct Tray<P> {
    /// The app's, by which a panel remembers what a person set for it.
    id: String,
    title: String,
    /// At each size there is.
    icon: Vec<Picture>,
    menu: Vec<Entry<P>>,
    /// What was ever in the menu; its place here, from 1, is its number.
    known: Vec<P>,
    /// Counts the menu's changes.
    revision: u32,
    panel: Panel,
    token: Option<String>,
}

/// What the panel that asked last has of the menu as it is now.
#[derive(Debug, Default)]
struct Panel {
    /// Its name on the bus.
    name: String,
    /// The menus it has read.
    read: Vec<i32>,
    /// It was told of those it hasn't.
    told: bool,
}

impl<P: Clone + PartialEq> Tray<P> {
    pub fn new(id: &str, title: &str, icon: Vec<Picture>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon,
            menu: Vec::new(),
            known: Vec::new(),
            revision: 0,
            panel: Panel::default(),
            token: None,
        }
    }

    /// Put it in the tray, now and whenever there is one again. False while
    /// there is none.
    pub fn register(&mut self, bus: &mut Bus) -> Result<bool, Fault> {
        bus.listen(&format!(
            "type='signal',sender='{0}',interface='{0}',member='NameOwnerChanged',arg0='{1}'",
            DAEMON.name, WATCHER.name
        ))?;
        Self::announce(bus)
    }

    fn announce(bus: &mut Bus) -> Result<bool, Fault> {
        let mut path = Out::default();
        // The path alone: the item is under this connection's own name.
        path.string(ITEM_PATH);
        match bus.call(WATCHER, "RegisterStatusNotifierItem", &path, WITHIN) {
            Ok(_) => Ok(true),
            Err(Fault::Refused { .. }) => Ok(false),
            Err(lost) => Err(lost),
        }
    }

    /// Have another menu, or the same.
    pub fn show(&mut self, bus: &mut Bus, menu: Vec<Entry<P>>) -> Result<(), Fault> {
        if self.menu == menu {
            return Ok(());
        }
        learn(&mut self.known, &menu);
        self.menu = menu;
        self.revision = self.revision.wrapping_add(1);
        self.panel = Panel::default();
        self.updated(bus, ROOT)
    }

    /// Tell panels that a menu is to be read again.
    fn updated(&self, bus: &mut Bus, id: i32) -> Result<(), Fault> {
        let mut updated = Out::default();
        updated.u32(self.revision).i32(id);
        bus.signal(MENU_PATH, MENU, "LayoutUpdated", &updated)
    }

    /// Answer a message, where it is for the tray.
    pub fn take(&mut self, bus: &mut Bus, message: &Message) -> Result<Heard<P>, Fault> {
        let mut args = In::new(&message.body);
        if !message.is_call() {
            if message.is(DAEMON.interface, "NameOwnerChanged") {
                let (name, _, owner) = (args.string(), args.string(), args.string());
                if name != Some(WATCHER.name) {
                    return Ok(Heard::Answered);
                }
                let there = owner.is_some_and(|owner| !owner.is_empty());
                return Ok(Heard::Placed(there && Self::announce(bus)?));
            }
            return Ok(Heard::Other);
        }
        let path = message.path.as_deref().unwrap_or_default();
        if ![ITEM_PATH, MENU_PATH].contains(&path) {
            return Ok(Heard::Other);
        }
        let own = if path == ITEM_PATH { ITEM } else { MENU };
        let panel = message.sender().unwrap_or_default();
        if path == MENU_PATH && self.panel.name != panel {
            self.panel = Panel {
                name: panel.into(),
                ..Panel::default()
            };
        }
        let mut unread = Vec::new();
        let mut answer = Out::default();
        let mut heard = Heard::Answered;
        let known = if message.is(PEER, "Ping") {
            true
        } else if message.is(PROPERTIES, "Get") {
            let _interface = args.string();
            let name = args.string().unwrap_or_default();
            self.property(path, name, &mut answer)
        } else if message.is(PROPERTIES, "GetAll") {
            self.properties(path, &mut answer);
            true
        } else if message.interface.as_deref().is_some_and(|i| i != own) {
            false
        } else if path == ITEM_PATH {
            match message.member.as_deref() {
                Some("ProvideXdgActivationToken") => {
                    self.token = args.string().map(str::to_string);
                    true
                }
                Some("Activate") => {
                    heard = Heard::Opened {
                        token: self.token.take().filter(|token| !token.is_empty()),
                    };
                    true
                }
                // The panel opens the menu by itself; a middle click and the
                // wheel do nothing here.
                Some("ContextMenu" | "SecondaryActivate" | "Scroll") => true,
                _ => false,
            }
        } else {
            match message.member.as_deref() {
                Some("GetLayout") => {
                    let parent = args.i32().unwrap_or(ROOT);
                    let one_level = args.i32() == Some(1);
                    answer.u32(self.revision);
                    let there = self.layout(parent, &mut answer);
                    if there {
                        unread = self.read(parent, one_level);
                    }
                    there
                }
                Some("GetGroupProperties") => {
                    let asked = args.i32s().unwrap_or_default();
                    self.group(&asked, &mut answer);
                    true
                }
                Some("Event") => {
                    if let Some(pick) = clicked(&mut args).and_then(|id| self.picked(id)) {
                        heard = Heard::Picked(pick);
                    }
                    true
                }
                // Several at once, which is how Waybar tells of a single one.
                Some("EventGroup") => {
                    let events = args.array("(", |args| {
                        let id = clicked(args.structure());
                        args.pass_over("v")?;
                        args.u32().map(|_| id)
                    });
                    let mut ids = events.unwrap_or_default().into_iter().flatten();
                    if let Some(pick) = ids.find_map(|id| self.picked(id)) {
                        heard = Heard::Picked(pick);
                    }
                    answer.array("i", |_| {});
                    true
                }
                // Whether to read it again first.
                Some("AboutToShow") => {
                    let id = args.i32().unwrap_or(ROOT);
                    answer.bool(!self.panel.read.contains(&id));
                    true
                }
                // Which of these to.
                Some("AboutToShowGroup") => {
                    let mut asked = args.i32s().unwrap_or_default();
                    asked.retain(|id| !self.panel.read.contains(id));
                    answer
                        .array("i", |out| {
                            for id in asked {
                                out.i32(id);
                            }
                        })
                        .array("i", |_| {});
                    true
                }
                _ => false,
            }
        };
        if known {
            bus.answer(message, &answer)?;
        } else {
            bus.refuse(message, bus::UNKNOWN_METHOD, "The tray has no such thing.")?;
        }
        for id in unread {
            self.updated(bus, id)?;
        }
        Ok(heard)
    }

    /// The panel has read a menu, alone or with all below it: the menus to
    /// tell it of. KDE's reads one below only once the pointer is on it, which
    /// is too late for it to open then; told of it, it reads it at once.
    fn read(&mut self, menu: i32, alone: bool) -> Vec<i32> {
        let mut below = Vec::new();
        self.each(&mut |id, entry, _| {
            if matches!(entry, Some(Entry::Below { .. })) {
                below.push(id);
            }
        });
        let panel = &mut self.panel;
        panel.read.push(menu);
        if !alone {
            panel.read.append(&mut below);
        }
        // Once, so that no panel is kept asking.
        let tell = menu == ROOT && !std::mem::replace(&mut panel.told, true);
        below.retain(|id| tell && !panel.read.contains(id));
        below
    }

    /// What a number stands for: only what is in the menu now, and can be
    /// picked.
    fn picked(&self, id: i32) -> Option<P> {
        fn find<P: PartialEq>(entries: &[Entry<P>], wanted: &P) -> bool {
            entries.iter().any(|entry| match entry {
                Entry::Pick { pick, enabled, .. } => *enabled && pick == wanted,
                Entry::Below {
                    entries, enabled, ..
                } => *enabled && find(entries, wanted),
                _ => false,
            })
        }
        let place = usize::try_from(id).ok()?.checked_sub(1)?;
        let pick = self.known.get(place)?;
        find(&self.menu, pick).then(|| pick.clone())
    }

    fn property(&self, path: &str, name: &str, out: &mut Out) -> bool {
        if path == MENU_PATH {
            match name {
                "Version" => out.value(Value::U32(3)),
                "Status" => out.value(Value::Text("normal")),
                "TextDirection" => out.value(Value::Text("ltr")),
                "IconThemePath" => out.variant("as", |out| {
                    out.array("s", |_| {});
                }),
                _ => return false,
            };
            return true;
        }
        match name {
            "Category" => out.value(Value::Text("Hardware")),
            "Id" => out.value(Value::Text(&self.id)),
            "Title" => out.value(Value::Text(&self.title)),
            "Status" => out.value(Value::Text("Active")),
            "WindowId" => out.value(Value::I32(0)),
            // By its pixels alone: a copy that runs from a folder has no icon
            // among the desktop's.
            "IconName" | "OverlayIconName" | "AttentionIconName" | "AttentionMovieName"
            | "IconThemePath" => out.value(Value::Text("")),
            "IconPixmap" => out.variant(PICTURES, |out| pictures(out, &self.icon)),
            "OverlayIconPixmap" | "AttentionIconPixmap" => {
                out.variant(PICTURES, |out| pictures(out, &[]))
            }
            "ToolTip" => out.variant("(sa(iiay)ss)", |out| {
                out.structure(|out| {
                    out.string("");
                    pictures(out, &[]);
                    out.string(&self.title).string("");
                });
            }),
            "ItemIsMenu" => out.value(Value::Bool(false)),
            "Menu" => out.value(Value::Path(MENU_PATH)),
            _ => return false,
        };
        true
    }

    fn properties(&self, path: &str, out: &mut Out) {
        const ITEMS: [&str; 16] = [
            "Category",
            "Id",
            "Title",
            "Status",
            "WindowId",
            "IconName",
            "IconPixmap",
            "OverlayIconName",
            "OverlayIconPixmap",
            "AttentionIconName",
            "AttentionIconPixmap",
            "AttentionMovieName",
            "IconThemePath",
            "ToolTip",
            "ItemIsMenu",
            "Menu",
        ];
        const MENUS: [&str; 4] = ["Version", "Status", "TextDirection", "IconThemePath"];
        let names: &[&str] = if path == MENU_PATH { &MENUS } else { &ITEMS };
        out.array("{sv}", |out| {
            for name in names {
                out.entry(|out| {
                    out.string(name);
                    self.property(path, name, out);
                });
            }
        });
    }

    /// The entry numbered `from` with all that is below it, or the whole menu.
    fn layout(&self, from: i32, out: &mut Out) -> bool {
        let mut found = false;
        self.each(&mut |id, entry, below| {
            if id == from && !found {
                found = true;
                self.write(id, entry, below, out);
            }
        });
        found
    }

    fn group(&self, asked: &[i32], out: &mut Out) {
        out.array("(ia{sv})", |out| {
            self.each(&mut |id, entry, _| {
                if asked.is_empty() || asked.contains(&id) {
                    out.structure(|out| {
                        out.i32(id);
                        describe(entry, out);
                    });
                }
            });
        });
    }

    /// Visit the menu itself, then every entry, a menu before what is below
    /// it: its number, the entry, and what is below.
    fn each<'a>(&'a self, visit: &mut dyn FnMut(i32, Option<&'a Entry<P>>, &'a [Entry<P>])) {
        fn walk<'a, P: Clone + PartialEq>(
            tray: &'a Tray<P>,
            entries: &'a [Entry<P>],
            place: &mut i32,
            visit: &mut dyn FnMut(i32, Option<&'a Entry<P>>, &'a [Entry<P>]),
        ) {
            for entry in entries {
                let id = tray.number(entry, place);
                let below = below(entry);
                visit(id, Some(entry), below);
                walk(tray, below, place, visit);
            }
        }
        visit(ROOT, None, &self.menu);
        walk(self, &self.menu, &mut PLACES.clone(), visit);
    }

    /// An entry's number. `place` counts those that nobody picks.
    fn number(&self, entry: &Entry<P>, place: &mut i32) -> i32 {
        if let Entry::Pick { pick, .. } = entry
            && let Some(at) = self.known.iter().position(|known| known == pick)
        {
            return i32::try_from(at + 1).unwrap_or(PLACES);
        }
        *place += 1;
        *place
    }

    fn write(&self, id: i32, entry: Option<&Entry<P>>, entries: &[Entry<P>], out: &mut Out) {
        // The numbers of what is below, as a walk of the whole menu gives them.
        let mut numbers = Vec::new();
        self.each(&mut |id, entry, _| numbers.push((entry.map(std::ptr::from_ref), id)));
        let number = |entry: &Entry<P>| {
            let found = numbers
                .iter()
                .find(|(one, _)| *one == Some(std::ptr::from_ref(entry)));
            found.map_or(ROOT, |(_, id)| *id)
        };
        write(id, entry, entries, &number, out);
    }
}

/// The entry that an event is about, where it was clicked. What comes after
/// says nothing more.
fn clicked(event: &mut In) -> Option<i32> {
    let id = event.i32()?;
    (event.string()? == "clicked").then_some(id)
}

fn write<P>(
    id: i32,
    entry: Option<&Entry<P>>,
    entries: &[Entry<P>],
    number: &dyn Fn(&Entry<P>) -> i32,
    out: &mut Out,
) {
    out.structure(|out| {
        out.i32(id);
        describe(entry, out);
        out.array("v", |out| {
            for entry in entries {
                out.variant("(ia{sv}av)", |out| {
                    write(number(entry), Some(entry), below(entry), number, out);
                });
            }
        });
    });
}

fn below<P>(entry: &Entry<P>) -> &[Entry<P>] {
    match entry {
        Entry::Below { entries, .. } => entries,
        _ => &[],
    }
}

/// An entry's properties; the menu's own, where there is none.
fn describe<P>(entry: Option<&Entry<P>>, out: &mut Out) {
    let text = |out: &mut Out, key: &str, value: &str| {
        out.entry(|out| {
            out.string(key).value(Value::Text(value));
        });
    };
    out.array("{sv}", |out| match entry {
        None => text(out, "children-display", "submenu"),
        Some(Entry::Line) => text(out, "type", "separator"),
        Some(Entry::Title(words)) => {
            text(out, "label", &escaped(words));
            disabled(out);
        }
        Some(Entry::Pick {
            words,
            enabled,
            ticked,
            ..
        }) => {
            text(out, "label", &escaped(words));
            if !enabled {
                disabled(out);
            }
            if let Some(ticked) = ticked {
                text(out, "toggle-type", "checkmark");
                out.entry(|out| {
                    out.string("toggle-state")
                        .value(Value::I32(i32::from(*ticked)));
                });
            }
        }
        Some(Entry::Below { words, enabled, .. }) => {
            text(out, "label", &escaped(words));
            if !enabled {
                disabled(out);
            }
            text(out, "children-display", "submenu");
        }
    });
}

fn disabled(out: &mut Out) {
    out.entry(|out| {
        out.string("enabled").value(Value::Bool(false));
    });
}

/// A label takes an underscore for the mark of the letter that picks it.
fn escaped(words: &str) -> String {
    words.replace('_', "__")
}

/// Add what `menu` has and `known` hasn't.
fn learn<P: Clone + PartialEq>(known: &mut Vec<P>, menu: &[Entry<P>]) {
    for entry in menu {
        match entry {
            Entry::Pick { pick, .. } if !known.contains(pick) => known.push(pick.clone()),
            entry => learn(known, below(entry)),
        }
    }
}

const PICTURES: &str = "a(iiay)";

/// Pictures as the panel takes them: each pixel's opacity first, then its red,
/// green and blue.
fn pictures(out: &mut Out, pictures: &[Picture]) {
    out.array("(iiay)", |out| {
        for picture in pictures {
            let argb: Vec<u8> = picture
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|[red, green, blue, opacity]| [*opacity, *red, *green, *blue])
                .collect();
            out.structure(|out| {
                out.i32(picture.width.cast_signed())
                    .i32(picture.height.cast_signed())
                    .bytes(&argb);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;
    use std::process::Command;

    use super::*;

    fn menu(ticked: bool) -> Vec<Entry<&'static str>> {
        vec![
            Entry::title("Parsec_Display"),
            Entry::Line,
            Entry::pick("Add display", "add"),
            Entry::below(
                "Options",
                vec![
                    Entry::pick("Restore displays", "restore").ticked(ticked),
                    Entry::pick("Fallback display", "fallback")
                        .ticked(false)
                        .enabled(false),
                ],
            ),
            Entry::pick("Exit", "exit"),
        ]
    }

    fn tray() -> Tray<&'static str> {
        let icon = Picture {
            width: 1,
            height: 2,
            rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        Tray::new("app", "ParsecDisplay v2", vec![icon])
    }

    /// What systemd's own tool reads in a body.
    fn numbers(tray: &Tray<&'static str>) -> Vec<(i32, String)> {
        let mut found = Vec::new();
        tray.each(&mut |id, entry, _| {
            let words = match entry {
                Some(Entry::Pick { words, .. } | Entry::Below { words, .. }) => words.clone(),
                Some(Entry::Title(words)) => words.clone(),
                _ => String::new(),
            };
            found.push((id, words));
        });
        found
    }

    #[test]
    fn keeps_a_picks_number_when_the_menu_changes() {
        let mut tray = tray();
        let first = menu(true);
        learn(&mut tray.known, &first);
        tray.menu = first;
        let before = numbers(&tray);
        let mut ids: Vec<i32> = before.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before.len(), "each its own");
        let exit = before.iter().find(|(_, words)| words == "Exit").unwrap().0;
        assert_eq!(tray.picked(exit), Some("exit"));
        let fallback = before.iter().find(|(_, words)| words.starts_with("Fall"));
        assert_eq!(tray.picked(fallback.unwrap().0), None, "greyed out");
        assert_eq!(tray.picked(ROOT), None);
        assert_eq!(tray.picked(PLACES + 1), None);
        assert_eq!(tray.picked(-1), None);

        // One more entry above it, and it's still the same; gone, it's none.
        let mut second = menu(false);
        second.insert(3, Entry::pick("Remove last display", "remove"));
        learn(&mut tray.known, &second);
        tray.menu = second;
        assert!(numbers(&tray).contains(&(exit, "Exit".into())));
        tray.menu.pop();
        assert_eq!(tray.picked(exit), None);
    }

    /// The tray on a real bus: a made-up watcher and panel ask, and systemd's
    /// own tool reads the answers.
    #[test]
    #[ignore = "needs a session bus of its own: scripts/test-linux.sh"]
    fn is_read_and_picked_from_on_a_real_bus() {
        assert!(
            std::env::var_os("VDD_TEST_SESSION").is_some(),
            "this would be your own session: run scripts/test-linux.sh"
        );
        let mut watcher = Bus::open().unwrap();
        let (tell, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bus = Bus::open().unwrap();
            let mut tray = tray();
            tray.show(&mut bus, menu(true)).unwrap();
            assert!(!tray.register(&mut bus).unwrap(), "no tray yet");
            tell.send(Heard::Other).unwrap();
            loop {
                // First what came with an answer, which no wait tells of.
                while let Some(message) = bus.take().unwrap() {
                    match tray.take(&mut bus, &message).unwrap() {
                        Heard::Other | Heard::Answered => {}
                        news => {
                            if news == Heard::Picked("restore") {
                                tray.show(&mut bus, menu(false)).unwrap();
                            }
                            tell.send(news).unwrap();
                        }
                    }
                }
                crate::wait([bus.as_fd()], None).unwrap();
                bus.read().unwrap();
            }
        });
        let soon = Duration::from_secs(5);
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Other));

        // A tray comes, and the item is put in it.
        assert!(watcher.own(WATCHER.name).unwrap());
        let item = loop {
            let Some(message) = watcher.take().unwrap() else {
                assert_eq!(crate::wait([watcher.as_fd()], Some(soon)).unwrap(), [true]);
                watcher.read().unwrap();
                continue;
            };
            if message.is(WATCHER.interface, "RegisterStatusNotifierItem") {
                assert_eq!(In::new(&message.body).string(), Some(ITEM_PATH));
                watcher.answer(&message, &Out::default()).unwrap();
                break message.sender().unwrap().to_string();
            }
        };
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Placed(true)));
        let busctl = |args: &[&str]| {
            let output = Command::new("busctl")
                .args(["--user", "call", "--", &item])
                .args(args)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            assert!(output.status.success(), "{args:?}: {output:?}");
            text
        };
        let get = [ITEM_PATH, PROPERTIES, "Get", "ss", ITEM];
        let get = |name| busctl(&[&get[..], &[name]].concat());
        assert_eq!(get("Title"), "v s \"ParsecDisplay v2\"");
        assert_eq!(get("Menu"), "v o \"/MenuBar\"");
        assert_eq!(
            get("IconPixmap"),
            "v a(iiay) 1 1 2 8 4 1 2 3 8 5 6 7",
            "opacity first"
        );
        assert_eq!(
            get("ToolTip"),
            "v (sa(iiay)ss) \"\" 0 \"ParsecDisplay v2\" \"\""
        );
        let all = busctl(&[ITEM_PATH, PROPERTIES, "GetAll", "s", ITEM]);
        assert!(all.starts_with("a{sv} 16 \"Category\" s \"Hardware\""));

        // The panel's own question, answered as a tree.
        let layout = [MENU_PATH, MENU, "GetLayout", "iias", "0", "-1", "0"];
        let layout = busctl(&layout);
        assert_eq!(
            layout,
            "u(ia{sv}av) 1 0 1 \"children-display\" s \"submenu\" 5 \
             (ia{sv}av) 1048577 2 \"label\" s \"Parsec__Display\" \"enabled\" b false 0 \
             (ia{sv}av) 1048578 1 \"type\" s \"separator\" 0 \
             (ia{sv}av) 1 1 \"label\" s \"Add display\" 0 \
             (ia{sv}av) 1048579 2 \"label\" s \"Options\" \"children-display\" s \"submenu\" 2 \
             (ia{sv}av) 2 3 \"label\" s \"Restore displays\" \"toggle-type\" s \"checkmark\" \
             \"toggle-state\" i 1 0 \
             (ia{sv}av) 3 4 \"label\" s \"Fallback display\" \"enabled\" b false \
             \"toggle-type\" s \"checkmark\" \"toggle-state\" i 0 0 \
             (ia{sv}av) 4 1 \"label\" s \"Exit\" 0"
        );
        let group = [MENU_PATH, MENU, "GetGroupProperties", "aias"];
        let group = busctl(&[&group[..], &["2", "4", "1", "0"]].concat());
        assert_eq!(
            group,
            "a(ia{sv}) 2 1 1 \"label\" s \"Add display\" 4 1 \"label\" s \"Exit\""
        );

        // KDE's panel reads one menu at a time: it's told of those below.
        let panel = Peer {
            name: &item,
            path: MENU_PATH,
            interface: MENU,
        };
        watcher
            .listen("type='signal',member='LayoutUpdated'")
            .unwrap();
        let mut ask = |member: &str, id: i32| {
            let mut args = Out::default();
            args.i32(id);
            if member == "GetLayout" {
                args.i32(1).array("s", |_| {});
            }
            let answer = watcher.call(panel, member, &args, soon).unwrap();
            let mut told = Vec::new();
            loop {
                while let Some(message) = watcher.take().unwrap() {
                    if message.is(MENU, "LayoutUpdated") {
                        let mut args = In::new(&message.body);
                        assert_eq!(args.u32(), Some(1), "the menu is as it was");
                        told.extend(args.i32());
                    }
                }
                let more = crate::wait([watcher.as_fd()], Some(Duration::from_millis(50)));
                if more.unwrap() == [false] {
                    break;
                }
                watcher.read().unwrap();
            }
            (answer, told)
        };
        const YES: [u8; 4] = [1, 0, 0, 0];
        const NO: [u8; 4] = [0; 4];
        let options = PLACES + 3;
        assert_eq!(ask("AboutToShow", ROOT), (YES.into(), vec![]));
        assert_eq!(ask("GetLayout", ROOT).1, [options]);
        assert_eq!(ask("AboutToShow", options), (YES.into(), vec![]));
        assert_eq!(ask("GetLayout", options).1, []);
        assert_eq!(ask("AboutToShow", options), (NO.into(), vec![]));
        assert_eq!(ask("AboutToShow", ROOT), (NO.into(), vec![]));
        assert_eq!(ask("GetLayout", ROOT).1, [], "it was told once");

        // Clicks, on the icon and in the menu.
        busctl(&[ITEM_PATH, ITEM, "ProvideXdgActivationToken", "s", "token-7"]);
        busctl(&[ITEM_PATH, ITEM, "Activate", "ii", "10", "20"]);
        let token = Some("token-7".to_string());
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Opened { token }));
        let click = [MENU_PATH, MENU, "Event", "isvu"];
        let click = |id| busctl(&[&click[..], &[id, "clicked", "s", "", "0"]].concat());
        click("2");
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Picked("restore")));
        click("3");
        click("4");
        assert_eq!(
            heard.recv_timeout(soon),
            Ok(Heard::Picked("exit")),
            "and nothing for the greyed out one"
        );
        // The same as Waybar has it, where the pointer went over another first.
        let group = [MENU_PATH, MENU, "EventGroup", "a(isvu)", "2"];
        let hovered = ["1048579", "opened", "i", "0", "7"];
        let picked = ["1", "clicked", "i", "0", "8"];
        assert_eq!(busctl(&[&group[..], &hovered, &picked].concat()), "ai 0");
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Picked("add")));
        let shown = [
            MENU_PATH,
            MENU,
            "AboutToShowGroup",
            "ai",
            "2",
            "0",
            "1048579",
        ];
        assert_eq!(busctl(&shown), "aiai 2 0 1048579 0", "a panel yet unknown");
        let layout = busctl(&[MENU_PATH, MENU, "GetLayout", "iias", "2", "-1", "0"]);
        assert!(layout.starts_with("u(ia{sv}av) 2 2 3 "), "{layout}");
        assert!(layout.contains("\"toggle-state\" i 0"), "{layout}");
        watcher.give_up(WATCHER.name).unwrap();
        assert_eq!(heard.recv_timeout(soon), Ok(Heard::Placed(false)));
    }
}
