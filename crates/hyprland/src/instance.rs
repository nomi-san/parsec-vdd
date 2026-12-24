//! The Hyprlands that run for this user. Each has a folder for its own, in
//! the session's: there are its socket, and a file that says which of the
//! Wayland sockets it's at.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use vdd_session::folders;

/// Where to reach one.
#[derive(Debug, PartialEq, Eq)]
pub struct Instance {
    /// Its own socket, for commands.
    pub commands: PathBuf,
    pub wayland: PathBuf,
}

/// The one this program was started in.
pub fn named() -> Option<Instance> {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let runtime = folders::runtime()?;
    let signature = variable("HYPRLAND_INSTANCE_SIGNATURE")?;
    let instance = at(&runtime, &runtime.join("hypr").join(signature))?;
    // Another compositor in a window there passes that variable on, but has
    // a display of its own.
    let display = variable("WAYLAND_DISPLAY");
    let same = display.is_none_or(|display| runtime.join(display) == instance.wayland);
    same.then_some(instance)
}

/// Every one there is a folder of, the latest first: also of one that crashed.
pub fn all() -> Vec<Instance> {
    folders::runtime().map_or_else(Vec::new, |runtime| all_in(&runtime))
}

fn all_in(runtime: &Path) -> Vec<Instance> {
    let folders = std::fs::read_dir(runtime.join("hypr")).into_iter();
    let mut found: Vec<(Option<SystemTime>, PathBuf)> = folders
        .flatten()
        .flatten()
        .map(|entry| {
            let since = entry.metadata().and_then(|about| about.modified());
            (since.ok(), entry.path())
        })
        .collect();
    found.sort();
    let latest_first = found.into_iter().rev();
    latest_first
        .filter_map(|(_, folder)| at(runtime, &folder))
        .collect()
}

/// The one of a folder, whose file has its process and its Wayland socket, a
/// line for each.
fn at(runtime: &Path, folder: &Path) -> Option<Instance> {
    let about = std::fs::read_to_string(folder.join("hyprland.lock")).ok()?;
    let socket = about.lines().nth(1)?.trim();
    (!socket.is_empty()).then(|| Instance {
        commands: folder.join(".socket.sock"),
        wayland: runtime.join(socket),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_one_that_says_where_it_is() {
        let runtime = std::env::temp_dir().join(format!("pd-hypr-{}", std::process::id()));
        let folder = |name: &str| runtime.join("hypr").join(name);
        for (name, about) in [
            ("a", Some("41\nwayland-1\n")),
            ("b", Some("42\nwayland-2\n")),
            ("c", Some("43\n")),
            ("d", None),
        ] {
            std::fs::create_dir_all(folder(name)).unwrap();
            if let Some(about) = about {
                std::fs::write(folder(name).join("hyprland.lock"), about).unwrap();
            }
        }
        let mut found = all_in(&runtime);
        found.sort_by(|a, b| a.commands.cmp(&b.commands));
        let of = |name: &str, socket: &str| Instance {
            commands: folder(name).join(".socket.sock"),
            wayland: runtime.join(socket),
        };
        assert_eq!(found, [of("a", "wayland-1"), of("b", "wayland-2")]);
        assert_eq!(all_in(&folder("d")), []);
        std::fs::remove_dir_all(&runtime).unwrap();
    }
}
