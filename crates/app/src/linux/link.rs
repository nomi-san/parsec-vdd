//! The event loop's own connection to the desktop, for what winit has no words
//! for.

use std::error::Error;

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{Connection, Proxy};
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use winit::platform::wayland::WindowExtWayland;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::Window;

/// The connection, and what the window is on it: both for as long as the window
/// is there.
pub fn to(window: &Window) -> Result<(Connection, XdgToplevel), Box<dyn Error>> {
    let RawDisplayHandle::Wayland(display) = window.display_handle()?.as_raw() else {
        return Err("it isn't on Wayland".into());
    };
    let toplevel = window.xdg_toplevel().ok_or("it isn't on Wayland")?;
    // SAFETY: the event loop's connection, which outlives the window.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    // SAFETY: the window's own, there for as long as the window is.
    let toplevel =
        unsafe { ObjectId::from_ptr(XdgToplevel::interface(), toplevel.as_ptr().cast())? };
    let toplevel = XdgToplevel::from_id(&connection, toplevel)?;
    Ok((connection, toplevel))
}

/// What isn't ended by a request, for want of one or after an error. It's let
/// go before its queue is, as its next event would find none, which ends the
/// program.
pub struct Leftovers(pub Connection, pub Vec<ObjectId>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for one in &self.1 {
            let _ = self.0.backend().destroy_object(one);
        }
    }
}
