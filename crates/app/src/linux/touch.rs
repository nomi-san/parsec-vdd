//! Moving the window with a finger. The desktop wants to know which press it is
//! that moves a window, by its number, and winit has only the mouse's: so this
//! hears the touches too.

use std::error::Error;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use winit::window::Window;

use super::link::{self, Leftovers};

pub struct Touches {
    heard: Heard,
    seat: WlSeat,
    toplevel: XdgToplevel,
    // In the order they are to be dropped.
    left: Leftovers,
    queue: EventQueue<Heard>,
}

#[derive(Default)]
struct Heard {
    /// The touch screen, if there is one.
    touch: Option<WlTouch>,
    /// Each finger on the window, as winit numbers them, and its press' number.
    down: Vec<(u64, u32)>,
}

impl Touches {
    pub fn of(window: &Window) -> Result<Self, Box<dyn Error>> {
        let (connection, toplevel) = link::to(window)?;
        let (globals, queue) = registry_queue_init::<Heard>(&connection)?;
        let left = Leftovers(connection, vec![globals.registry().id()]);
        // The first version with a request to end it.
        let seat = globals.bind(&queue.handle(), 5..=5, ())?;
        let mut touches = Self {
            heard: Heard::default(),
            seat,
            toplevel,
            left,
            queue,
        };
        // It answers with what it has.
        touches.queue.roundtrip(&mut touches.heard)?;
        Ok(touches)
    }

    /// Take in what the desktop has sent since. It comes with winit's events.
    pub fn listen(&mut self) {
        let _ = self.queue.dispatch_pending(&mut self.heard);
    }

    /// Move the window with this finger until it's lifted; false if it isn't on
    /// the window.
    pub fn move_window(&mut self, finger: u64) -> bool {
        self.listen();
        let mut down = self.heard.down.iter();
        let Some((_, press)) = down.find(|(one, _)| *one == finger) else {
            return false;
        };
        self.toplevel._move(&self.seat, *press);
        self.left.0.flush().is_ok()
    }
}

impl Drop for Touches {
    fn drop(&mut self) {
        if let Some(touch) = self.heard.touch.take() {
            touch.release();
        }
        self.seat.release();
    }
}

impl Dispatch<WlSeat, ()> for Heard {
    fn event(
        heard: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        else {
            return;
        };
        if !has.contains(Capability::Touch) {
            heard.down.clear();
            if let Some(touch) = heard.touch.take() {
                touch.release();
            }
        } else if heard.touch.is_none() {
            heard.touch = Some(seat.get_touch(handle, ()));
        }
    }
}

impl Dispatch<WlTouch, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlTouch,
        event: wl_touch::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_touch::Event::Down { serial, id, .. } => {
                heard.down.retain(|(one, _)| *one != id as u64);
                heard.down.push((id as u64, serial));
            }
            wl_touch::Event::Up { id, .. } => heard.down.retain(|(one, _)| *one != id as u64),
            wl_touch::Event::Cancel => heard.down.clear(),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Heard {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
