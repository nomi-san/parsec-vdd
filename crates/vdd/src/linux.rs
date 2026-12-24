//! `vdd` on Linux: Windows' commands, for the desktop's own virtual displays.
//!
//! What differs is what shells expect: it ends with 0 when all went well,
//! else 1, or 2 for a command it doesn't know, and errors go to the error
//! output.

/// Print a line. A reader that has seen enough, as `grep -q` has at the first
/// match, is no error.
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}

mod service;

use vdd_core::{DeviceState, Error, ModeChange, VirtualDisplay, sunshine};
use vdd_desktop::{Desktop, Scale};

const HELP: &str = "\
vdd command [args...]
    -a|add [NAME]    - Add a virtual display, showing NAME if given (see name)
    -r|remove        - Remove the last virtual display
            X        - Remove the virtual display at index X (number)
            all      - Remove all the virtual displays
    -l|list          - Show all the virtual displays and specs
            X        - Show only the virtual display at index X
    -n|name X NAME   - Give the virtual display at index X a name, which System
                        Settings shows; on KDE Plasma alone
            X        - Give it back its own name
    -s|set  X WxH    - Set resolution for a virtual display
                        where X is index number, WxH is size, e.g 1920x1080
            X @R     - Set only the refresh rate R, e.g @60, @120 (hz)
            X WxH@R  - Set full display mode as above, e.g 1920x1080@144
    scale   X S      - Set the scale of the virtual display at index X, e.g 1.5 or
                        150%; on Hyprland alone, others have it in their settings
    -v|version       - Show the desktop's version, and whether vdd works with it
    -h|help          - Show this help
    service install  - Start vdd at each sign-in, to bring back the displays there
                        were at the last sign-out and to run the fallback display
            remove   - Stop it, its displays with it, and start it no more
            status   - Show whether it runs, and its latest log lines
    --sunshine       - For list and add: show nothing but the name that Sunshine takes.
                        For add and set, when Sunshine runs them: use the resolution
                        and refresh rate that its client asks for, in place of WxH@R";

pub fn run(mut args: Vec<String>) -> i32 {
    let for_sunshine = crate::take_sunshine(&mut args);
    let result = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            say!("{HELP}");
            Ok(())
        }
        Some("-a" | "add") => add(&args, for_sunshine),
        Some("-r" | "remove") => remove(&args),
        Some("-l" | "list") => list(&args, for_sunshine),
        Some("-n" | "name") => name(&args),
        Some("-s" | "set") => set(&args, for_sunshine),
        Some("scale") => scale(&args),
        Some("-v" | "--version" | "version") => version(),
        Some("service") => service::main(&args[1..]),
        Some(other) => match for_windows(other) {
            Some(why) => Err(format!("'vdd {other}' is for Windows. {why}")),
            None => {
                eprintln!("Invalid command '{other}'\n{HELP}");
                return 2;
            }
        },
    };
    match result {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("Error: {message}");
            1
        }
    }
}

/// Why there's no such command here, where Windows has it.
fn for_windows(command: &str) -> Option<&'static str> {
    Some(match command {
        "hdr" => "Virtual displays have no HDR here.",
        "-c" | "custom" => "The desktop takes any mode as it is: see 'vdd set'.",
        "-g" | "gpu" => "The desktop draws the virtual displays on its own GPU.",
        "frames" => "Here every program of yours can stream them, through PipeWire.",
        "driver" => "The desktop makes the displays by itself.",
        "--driver" => "There is one way to add displays here.",
        _ => return None,
    })
}

fn text(error: Error) -> String {
    match error {
        Error::Unnamed => "This desktop has no names for virtual displays.".into(),
        error => error.to_string(),
    }
}

/// The words after the command's first `skip`, as one name: none when there
/// are none.
fn words(args: &[String], skip: usize) -> Option<String> {
    let text = args.get(skip..).unwrap_or_default().join(" ");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn index(arg: &str) -> Result<u32, String> {
    arg.parse()
        .map_err(|_| format!("Invalid display index '{arg}'."))
}

fn find(displays: &[VirtualDisplay], index: u32) -> Result<&VirtualDisplay, String> {
    displays
        .iter()
        .find(|display| display.index == index)
        .ok_or_else(|| text(Error::NotFound(index)))
}

/// For Sunshine, the output is the display's name and nothing else, for a
/// script to take, and the display has the mode that a client asks for.
fn add(args: &[String], for_sunshine: bool) -> Result<(), String> {
    let index = Desktop.add(words(args, 1).as_deref()).map_err(text)?;
    if !for_sunshine {
        say!("Added a virtual display with index {index}.");
    }
    let mut displays = Desktop.displays().map_err(text)?;
    if displays.iter().any(|one| one.index == index && !one.active) {
        let why = "The desktop could not turn it on, as when another session is on the screen. \
                   Turn it on in its display settings later.";
        if for_sunshine {
            eprintln!("{why}");
        } else {
            say!("{why}");
        }
    }
    if for_sunshine {
        // The display is there whatever becomes of this, so the stream may start.
        if let Some(mode) = sunshine::client_mode() {
            let set = find(&displays, index)
                .and_then(|display| sunshine::fit(&mode, |mode| put(display, mode)))
                .map(|(_, but)| but);
            if let Err(why) | Ok(Some(why)) = set {
                eprintln!("Warning: {why}");
            }
            // On GNOME another mode can come with another name.
            displays = Desktop.displays().map_err(text)?;
        }
        say!("{}", find(&displays, index)?.device_name);
    }
    service::refresh();
    Ok(())
}

fn remove(args: &[String]) -> Result<(), String> {
    let index = match args.get(1).map(String::as_str) {
        Some("all" | "*") => {
            Desktop.remove_all().map_err(text)?;
            say!("Removed all added displays.");
            return Ok(());
        }
        Some(arg) => index(arg)?,
        None => match Desktop.displays().map_err(text)?.last() {
            Some(display) => display.index,
            None => return Err("There are no virtual displays.".into()),
        },
    };
    Desktop.remove(index).map_err(text)?;
    say!("Removed display at index {index}.");
    Ok(())
}

/// Every display, or the one at an index. For Sunshine, their names and nothing
/// else, for a script to take.
fn list(args: &[String], for_sunshine: bool) -> Result<(), String> {
    let mut displays = Desktop.displays().map_err(text)?;
    if let Some(arg) = args.get(1) {
        let only = index(arg)?;
        find(&displays, only)?;
        displays.retain(|display| display.index == only);
    }
    if for_sunshine {
        if displays.is_empty() {
            return Err("There are no virtual displays.".into());
        }
        for display in &displays {
            say!("{}", display.device_name);
        }
        return Ok(());
    }
    for display in &displays {
        say!("Index: {}", display.index);
        say!(
            "  - Name: {}",
            display.monitor_name.as_deref().unwrap_or_default()
        );
        say!("  - Device: {}", display.device_name);
        match display.mode {
            Some(mode) if display.active => say!("  - Mode: {mode}"),
            _ => say!("  - Mode: (turned off)"),
        }
        say!(
            "  - Orientation: {} ({} degrees)",
            display.orientation.name(),
            display.orientation.degrees()
        );
        // Only a desktop without settings of its own for it says so here.
        let offer = Desktop.offer(display).ok();
        if let Some(scales) = offer.and_then(|offer| offer.scales) {
            say!("  - Scale: {}", scales.now);
        }
        say!(
            "  - Primary: {}",
            if display.primary { "yes" } else { "no" }
        );
    }
    if displays.is_empty() {
        say!("No virtual displays present.");
    }
    Ok(())
}

fn name(args: &[String]) -> Result<(), String> {
    let index = index(args.get(1).ok_or("Missing display index.")?)?;
    let name = words(args, 2);
    let displays = Desktop.displays().map_err(text)?;
    Desktop
        .rename(find(&displays, index)?, name.as_deref())
        .map_err(text)?;
    match name {
        Some(name) => say!("The display at index {index} shows '{name}'."),
        None => say!("The display at index {index} shows its own name again."),
    }
    Ok(())
}

/// For Sunshine, the mode is what its client asks for, or its size at least, and
/// a display that can't have it now doesn't stop the stream.
fn set(args: &[String], for_sunshine: bool) -> Result<(), String> {
    let index = index(args.get(1).ok_or("Missing display index.")?)?;
    let mode = match (words(args, 2), for_sunshine) {
        (Some(mode), false) => mode,
        (None, true) => sunshine::client_mode().ok_or(
            "Sunshine says no resolution and refresh rate: --sunshine is for commands that \
             Sunshine runs.",
        )?,
        (Some(_), true) => return Err("Give either a mode or --sunshine, not both.".into()),
        (None, false) => return Err("Missing resolution and/or refresh rate.".into()),
    };
    let displays = Desktop.displays().map_err(text)?;
    let display = find(&displays, index)?;
    let mode = if for_sunshine {
        match sunshine::fit(&mode, |mode| put(display, mode)) {
            Ok((mode, but)) => {
                if let Some(why) = but {
                    eprintln!("Warning: {why}");
                }
                mode
            }
            Err(why) => {
                eprintln!("Warning: {why}");
                return Ok(());
            }
        }
    } else {
        put(display, &mode)?;
        mode
    };
    say!("Display index {index} is set to '{mode}'.");
    Ok(())
}

/// Put a display at the mode that `mode` says.
fn put(display: &VirtualDisplay, mode: &str) -> Result<(), String> {
    let change = ModeChange::parse(mode).ok_or("Nothing to do, recheck your syntax.")?;
    Desktop.set_mode(display, change).map_err(text)
}

fn scale(args: &[String]) -> Result<(), String> {
    let index = index(args.get(1).ok_or("Missing display index.")?)?;
    let asked = args.get(2).ok_or("Missing scale.")?;
    let scale =
        Scale::parse(asked).ok_or_else(|| format!("'{asked}' is no scale: try 1.5 or 150%."))?;
    let displays = Desktop.displays().map_err(text)?;
    let set = Desktop
        .set_scale(find(&displays, index)?, scale)
        .map_err(text)?;
    if set == scale {
        say!("Display index {index} is at a scale of {set}.");
    } else {
        say!("Display index {index} is at a scale of {set}, the nearest that fits its size.");
    }
    Ok(())
}

fn version() -> Result<(), String> {
    // Says why, where it doesn't work.
    let about = Desktop.about().map_err(text)?;
    say!("{}", about.driver.name());
    say!("- Status: {}", DeviceState::Ok);
    say!(
        "- Version: {}",
        about.version.as_deref().unwrap_or("unknown")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_name_of_many_words() {
        let args = ["name", "1", " Living", "room "].map(String::from);
        assert_eq!(words(&args, 2).as_deref(), Some("Living room"));
        assert_eq!(words(&args, 4), None);
        assert_eq!(words(&args[..1], 2), None);
    }

    #[test]
    fn says_why_a_command_is_for_windows() {
        let args = |command: &str| vec![command.to_string()];
        for command in ["hdr", "custom", "-c", "gpu", "-g", "frames", "driver"] {
            assert_eq!(run(args(command)), 1, "{command}");
        }
        assert_eq!(run(args("ad")), 2, "no command at all");
        assert_eq!(run(args("set")), 1, "no index");
        assert_eq!(run(args("scale")), 1, "likewise");
        assert_eq!(run(args("help")), 0);
    }
}
