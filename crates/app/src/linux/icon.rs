//! The app's icon, for the tray and for the window. The desktop knows a window
//! by the app's `.desktop` file, and a copy that runs from a folder has none:
//! so the window brings its icon itself.

use std::error::Error;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;

use rustix::fs::{MemfdFlags, memfd_create};
use vdd_session::Picture;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1;
use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_v1::XdgToplevelIconV1;
use winit::platform::wayland::WindowExtWayland;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::Window;

/// The largest the tray takes. Panels draw it at some 22 to 48 pixels.
const SMALL: u32 = 64;
const SMALLEST: u32 = 32;

/// For the tray.
pub fn small() -> Vec<Picture> {
    let small = all().into_iter().filter(|one| one.width <= SMALL);
    small.collect()
}

/// At each size, the largest first.
fn all() -> Vec<Picture> {
    let image = crate::assets::icon();
    let [width, height] = image.resolution();
    let mut last = Picture {
        width: width as u32,
        height: height as u32,
        rgba: image
            .pixels()
            .iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect(),
    };
    let mut all = Vec::new();
    while last.width > SMALLEST {
        let half = halved(&last);
        all.push(std::mem::replace(&mut last, half));
    }
    all.push(last);
    all
}

/// Each four pixels as one.
fn halved(picture: &Picture) -> Picture {
    let (width, height) = (picture.width / 2, picture.height / 2);
    let at = |x: u32, y: u32, part: u32| {
        u32::from(picture.rgba[((y * picture.width + x) * 4 + part) as usize])
    };
    let rgba = (0..height)
        .flat_map(|y| (0..width).map(move |x| (2 * x, 2 * y)))
        .flat_map(|(x, y)| {
            (0..4).map(move |part| {
                let four = at(x, y, part)
                    + at(x + 1, y, part)
                    + at(x, y + 1, part)
                    + at(x + 1, y + 1, part);
                (four / 4) as u8
            })
        })
        .collect();
    Picture {
        width,
        height,
        rgba,
    }
}

/// Give the window its icon, where the desktop takes one. It shows from the
/// next frame on.
pub fn give(window: &Window) -> Result<(), Box<dyn Error>> {
    let RawDisplayHandle::Wayland(display) = window.display_handle()?.as_raw() else {
        return Err("it isn't on Wayland".into());
    };
    let toplevel = window.xdg_toplevel().ok_or("it isn't on Wayland")?;
    // SAFETY: the event loop's connection, which outlives the window.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<Quiet>(&connection)?;
    let mut left = Leftovers(connection.clone(), vec![globals.registry().id()]);
    let handle = queue.handle();
    // GNOME takes none: it goes by the `.desktop` file alone.
    let Ok(manager) = globals.bind::<XdgToplevelIconManagerV1, _, _>(&handle, 1..=1, ()) else {
        return Ok(());
    };
    left.1.push(manager.id());
    let shm: WlShm = globals.bind(&handle, 1..=1, ())?;
    left.1.push(shm.id());

    let icon = manager.create_icon(&handle, ());
    let mut buffers = Vec::new();
    for picture in all().iter().filter(|one| one.width >= SMALL) {
        let mut file = File::from(memfd_create("icon", MemfdFlags::CLOEXEC)?);
        file.write_all(&premultiplied(picture))?;
        let [width, height] = [picture.width, picture.height].map(u32::cast_signed);
        let row = width * 4;
        let pool = shm.create_pool(file.as_fd(), row * height, &handle, ());
        let buffer = pool.create_buffer(0, width, height, row, Format::Argb8888, &handle, ());
        icon.add_buffer(&buffer, 1);
        buffers.push(buffer);
        pool.destroy();
    }
    // SAFETY: the window's own, there for as long as the window is.
    let toplevel =
        unsafe { ObjectId::from_ptr(XdgToplevel::interface(), toplevel.as_ptr().cast())? };
    let toplevel = XdgToplevel::from_id(&connection, toplevel)?;
    manager.set_icon(&toplevel, Some(&icon));
    icon.destroy();
    manager.destroy();
    for buffer in buffers {
        buffer.destroy();
    }
    Ok(connection.flush()?)
}

/// A picture as Wayland takes it: each pixel's blue first, and its colours as
/// strong as it is opaque.
fn premultiplied(picture: &Picture) -> Vec<u8> {
    let strong = |color: u8, opacity: u8| (u16::from(color) * u16::from(opacity) / 255) as u8;
    let pixels = picture.rgba.as_chunks::<4>().0.iter();
    pixels
        .flat_map(|&[red, green, blue, opacity]| {
            let [blue, green, red] = [blue, green, red].map(|color| strong(color, opacity));
            [blue, green, red, opacity]
        })
        .collect()
}

/// What isn't ended by a request, for want of one or after an error. It's let
/// go before its queue is, as its next event would find none, which ends the
/// program.
struct Leftovers(Connection, Vec<ObjectId>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for one in &self.1 {
            let _ = self.0.backend().destroy_object(one);
        }
    }
}

/// Hears nothing of what is made here.
struct Quiet;

impl Dispatch<WlRegistry, GlobalListContents> for Quiet {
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

delegate_noop!(Quiet: ignore WlShm);
delegate_noop!(Quiet: ignore WlBuffer);
delegate_noop!(Quiet: ignore XdgToplevelIconManagerV1);
delegate_noop!(Quiet: WlShmPool);
delegate_noop!(Quiet: XdgToplevelIconV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_at_every_size() {
        let sizes = |all: Vec<Picture>| -> Vec<_> {
            all.iter().map(|one| (one.width, one.height)).collect()
        };
        assert_eq!(sizes(all()), [(256, 256), (128, 128), (64, 64), (32, 32)]);
        assert_eq!(sizes(small()), [(64, 64), (32, 32)]);
        for one in all() {
            assert_eq!(one.rgba.len(), (one.width * one.height * 4) as usize);
            assert!(one.rgba.chunks(4).any(|pixel| pixel[3] == 255));
        }
    }

    #[test]
    fn is_as_wayland_takes_it() {
        let two = Picture {
            width: 2,
            height: 1,
            rgba: vec![255, 128, 0, 255, 200, 100, 50, 51],
        };
        assert_eq!(premultiplied(&two), [0, 128, 255, 255, 10, 20, 40, 51]);
    }
}
