//! `vdd`, ParsecDisplay's command line: v1's commands and short flags, for
//! Parsec VDD and parsec-idd, with `--driver` to pick the driver.

#[cfg(windows)]
mod driver;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod parsec_installer;
#[cfg(windows)]
mod service;

#[cfg(target_os = "linux")]
use linux as cli;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(cli::run(args));
}

/// Take `--sunshine` from the commands that know it.
#[cfg(any(windows, target_os = "linux"))]
fn take_sunshine(args: &mut Vec<String>) -> bool {
    let knows = matches!(
        args.first().map(String::as_str),
        Some("-a" | "add" | "-l" | "list" | "-s" | "set")
    );
    let at = args.iter().position(|arg| arg == "--sunshine");
    at.filter(|_| knows).map(|at| args.remove(at)).is_some()
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::take_sunshine;

    #[test]
    fn takes_sunshine_from_the_commands_that_know_it() {
        let take = |words: &[&str]| {
            let mut args: Vec<String> = words.iter().map(|word| word.to_string()).collect();
            let taken = take_sunshine(&mut args);
            (taken, args.join(" "))
        };
        let taken = |left: &str| (true, left.to_string());
        assert_eq!(take(&["list", "--sunshine"]), taken("list"));
        assert_eq!(take(&["-l", "--sunshine", "1"]), taken("-l 1"));
        assert_eq!(take(&["add", "Desk", "--sunshine"]), taken("add Desk"));
        assert_eq!(take(&["set", "0", "--sunshine"]), taken("set 0"));
        assert!(!take(&["set", "0", "@60"]).0);
        // A display may be named so.
        let name = ["name", "0", "--sunshine"];
        assert_eq!(take(&name), (false, name.join(" ")));
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod cli {
    pub fn run(_: Vec<String>) -> i32 {
        println!("vdd runs on Windows and Linux only.");
        1
    }
}

#[cfg(windows)]
mod cli {
    use std::time::{Duration, Instant};

    use parsec_idd::frames as direct;
    use vdd_core::gpu::{self, vendor};
    use vdd_core::parsec::{self as parsec, CustomMode};
    use vdd_core::{
        DeviceState, Driver, DriverKind, Error, GpuTarget, ModeChange, VirtualDisplay, keeper,
        removal, settings, sunshine, topology,
    };
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

    const HELP: &str = "\
vdd [--driver parsec|idd] command [args...]
    -a|add [NAME]    - Add a virtual display; on Parsec VDD, only while the service runs;
                        on parsec-idd, showing NAME if given (see name)
    -r|remove        - Remove the virtual display with the highest index
            X        - Remove the virtual display at index X (number)
            all      - Remove all the added virtual displays
    -l|list          - Show all the added virtual displays and specs, with the ID that
                        Sunshine takes for each
            X        - Show only the virtual display at index X
    -n|name X NAME   - Give the virtual display at index X a name, which its monitor
                        shows every program: up to 13 characters of plain text.
                        parsec-idd only; Windows takes it for a new monitor, so its
                        scale starts afresh
            X        - Give it back its own name
    -s|set  X WxH    - Set resolution for a virtual display
                        where X is index number, WxH is size, e.g 1920x1080
            X @R     - Set only the refresh rate R, e.g @60, @120 (hz)
                        on Powershell, you should replace '@' with 'r'
            X WxH@R  - Set full display mode as above, e.g 1920x1080@144
    hdr X on|off     - Turn HDR on or off on the virtual display at index X, as
                        Windows' Settings does, where Windows offers it: on
                        parsec-idd's displays from Windows 11 23H2
    -c|custom        - List Parsec VDD's custom modes, which displays added after have,
                        and its parent GPU
            WxH@R... - Save up to 5 custom modes, e.g 2560x1440@144 (as administrator);
                        remove a display and add it again for it to have them
            clear    - Remove the custom modes (as administrator)
            --parent GPU - Save the parent GPU, auto, nvidia, amd or intel, and move
                        the virtual displays to it now (as administrator)
    -g|gpu           - List the GPUs, marking the one rendering the virtual displays
            X        - Render the virtual displays on GPU X (number from the list)
            nvidia   - Render them on the first NVIDIA GPU, likewise amd and intel
            auto     - parsec-idd only: let the driver pick; igpu for the power-saving one
    frames           - Show who may read the pictures of parsec-idd's displays straight
                        from the driver, as streaming hosts do
            all      - Let any program of a person signed in (as administrator): it then
                        sees the lock screen and Windows' permission prompts too
            admin    - Only programs run as administrator, as at first (as administrator)
    -v|version       - Query driver version and status
    -h|help          - Show this help
    service install  - Install and start the service that keeps Parsec VDD's displays
                        (as administrator)
            remove   - Stop and remove the service (as administrator)
            status   - Show the service's state and its latest log lines
    driver install   - Install parsec-idd, our own driver, or update it (as administrator);
                        with --if-newer, only when the one installed is older or not working;
                        exits with 0, 3010 when Windows must restart, else Windows' error;
                        with --driver parsec, Parsec VDD from INSTALLER, Parsec's own
                        parsec-vdd-0.41.0.0.exe or -0.45.0.0.exe, its files checked
            remove   - Remove it and its displays (as administrator)
    --driver NAME    - The driver to use: parsec (Parsec VDD) or idd (Open Parsec
                        Display, parsec-idd, our own); without it, the preferred one
    --sunshine       - For list and add: show nothing but the ID that Sunshine takes.
                        For add and set, when Sunshine runs them: use the resolution
                        and refresh rate that its client asks for, in place of WxH@R";

    pub fn run(mut args: Vec<String>) -> i32 {
        let result = take_driver(&mut args).and_then(|driver| {
            let sunshine = crate::take_sunshine(&mut args);
            match args.first().map(String::as_str) {
                None | Some("-h" | "help") => {
                    println!("{HELP}");
                    Ok(0)
                }
                Some("-a" | "add") => add(driver, &args, sunshine),
                Some("-r" | "remove") => remove(driver, &args),
                Some("-l" | "list") => list(driver, &args, sunshine),
                Some("-n" | "name") => name(driver, &args),
                Some("-s" | "set") => set(driver, &args, sunshine),
                Some("hdr") => hdr(driver, &args),
                Some("-c" | "custom") => custom(driver, &args),
                Some("-g" | "gpu") => set_gpu(driver, &args),
                Some("frames") => frames(&args),
                Some("-v" | "version") => version(driver),
                Some("service") => crate::service::main(&args[1..]),
                Some("driver") => crate::driver::main(driver, &args[1..]),
                Some(other) => {
                    println!("Invalid command '{other}'");
                    println!("{HELP}");
                    Ok(FAILED)
                }
            }
        });
        result.unwrap_or_else(|message| {
            println!("Error: {message}");
            FAILED
        })
    }

    /// The exit code of a command that did nothing of what it was asked.
    const FAILED: i32 = -1;

    /// Take `--driver NAME` or `--driver=NAME` from anywhere in `args`.
    fn take_driver(args: &mut Vec<String>) -> Result<Option<DriverKind>, String> {
        let Some(at) = args
            .iter()
            .position(|arg| arg == "--driver" || arg.starts_with("--driver="))
        else {
            return Ok(None);
        };
        let flag = args.remove(at);
        let name = match flag.strip_prefix("--driver=") {
            Some(name) => name.to_string(),
            None if at < args.len() => args.remove(at),
            None => return Err("Missing driver name: use parsec or idd.".into()),
        };
        DriverKind::parse(&name)
            .map(Some)
            .ok_or_else(|| format!("Invalid driver '{name}': use parsec or idd."))
    }

    fn driver(kind: DriverKind) -> Box<dyn Driver> {
        match kind {
            DriverKind::Parsec => Box::new(vdd_core::parsec::Parsec),
            DriverKind::Idd => Box::new(parsec_idd::Idd),
        }
    }

    fn installed(kind: DriverKind) -> bool {
        driver(kind).status().state != DeviceState::NotInstalled
    }

    /// `--driver`, else the preferred driver, else our own, unless only
    /// Parsec VDD is installed.
    fn chosen(flag: Option<DriverKind>) -> Box<dyn Driver> {
        driver(DriverKind::for_new(
            flag.or_else(settings::preferred_driver),
            installed(DriverKind::Idd),
            installed(DriverKind::Parsec),
        ))
    }

    /// The driver a new display goes on, as the app picks it: `--driver`,
    /// else the preferred driver, else our own, unless it isn't installed and
    /// Parsec VDD has its service to keep the display.
    fn chosen_for_add(flag: Option<DriverKind>) -> Box<dyn Driver> {
        driver(DriverKind::for_new(
            flag.or_else(settings::preferred_driver),
            installed(DriverKind::Idd),
            installed(DriverKind::Parsec) && keeper::running(),
        ))
    }

    fn text(error: Error) -> String {
        error.to_string()
    }

    /// The words after the command's first `skip`, as one name: none when
    /// there are none.
    fn words(args: &[String], skip: usize) -> Option<String> {
        let text = args.get(skip..).unwrap_or_default().join(" ");
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// The index is in the words alone: a host that runs this before a stream,
    /// as Sunshine does, takes any exit code but 0 for a failure.
    ///
    /// For Sunshine, the output is the display's ID and nothing else, for a
    /// script to take, and the display has the mode that a client asks for.
    fn add(flag: Option<DriverKind>, args: &[String], for_sunshine: bool) -> Result<i32, String> {
        let warn = |text: &str| {
            if for_sunshine {
                eprintln!("{text}");
            } else {
                println!("{text}");
            }
        };
        let name = words(args, 1);
        let driver = chosen_for_add(flag);
        let before = topology::before_add();
        let index = driver
            .add(name.as_deref())
            .map_err(|error| match (driver.kind(), error) {
                // What to do about it, which the app says with a button.
                (DriverKind::Parsec, Error::NoKeeper) => format!(
                    "{}. Install it with 'vdd service install' as administrator.",
                    Error::NoKeeper
                ),
                (DriverKind::Idd, Error::NotInstalled) => {
                    "parsec-idd is not installed: run 'vdd driver install' as administrator.".into()
                }
                (DriverKind::Idd, Error::Outdated) => {
                    "parsec-idd is older than this vdd: run 'vdd driver install' as administrator."
                        .into()
                }
                (_, error) => text(error),
            })?;
        if !for_sunshine {
            println!("Added a virtual display with index {index}.");
        }
        if let Some(before) = before {
            // Our own driver's controller sees to it itself.
            if driver.kind() == DriverKind::Parsec
                && let Err(error) = parsec::settle(&before, index)
            {
                warn(&format!(
                    "Warning: could not turn it on or extend the desktop ({error})."
                ));
            }
            // Left so, as a script may count on what Windows remembers; the app,
            // where a person sits at the monitor, turns it on again.
            if before.went_dark() {
                warn(
                    "Warning: Windows turned another monitor off, as it remembers for these \
                     displays. To have it back, press Win+P and choose Extend.",
                );
            }
        } else if !topology::may_arrange() {
            warn(
                "The PC is locked, or this session isn't the one on its screen (Remote \
                 Desktop, SSH), so Windows chooses the display's mode and place.",
            );
        }
        if for_sunshine {
            // The display is there whatever becomes of this, so the stream may start.
            if let Some(mode) = sunshine::client_mode() {
                let displays = driver.displays().unwrap_or_default();
                let set = find(&displays, index).and_then(|display| {
                    sunshine::fit(&mode, |mode| put(&*driver, display, mode)).map(|(_, but)| but)
                });
                if let Err(message) | Ok(Some(message)) = set {
                    warn(&format!("Warning: {message}"));
                }
            }
            match id_of_new(&*driver, index) {
                Some(id) => println!("{id}"),
                None => warn("Warning: Windows hasn't the display yet, so it has no ID."),
            }
        }
        Ok(0)
    }

    /// The ID Sunshine takes for a display just added, whose monitor may still
    /// be on its way.
    fn id_of_new(driver: &dyn Driver, index: u32) -> Option<String> {
        let start = Instant::now();
        loop {
            let id = sunshine::id(driver, index);
            if id.is_some() || start.elapsed() > Duration::from_secs(3) {
                return id;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Our own driver's unless `--driver` says otherwise: only its displays
    /// take a name.
    fn name(flag: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
        let arg = args.get(1).ok_or("Missing display index.")?;
        let index = arg
            .parse::<u32>()
            .map_err(|_| format!("Invalid display index '{arg}'."))?;
        let name = words(args, 2);
        let driver = driver(flag.unwrap_or(DriverKind::Idd));
        let displays = driver.displays().map_err(text)?;
        let display = displays
            .iter()
            .find(|display| display.index == index)
            .ok_or_else(|| text(Error::NotFound(index)))?;
        driver.rename(display, name.as_deref()).map_err(text)?;
        match name {
            Some(name) => println!("The display at index {index} shows '{name}'."),
            None => println!("The display at index {index} shows its own name again."),
        }
        Ok(0)
    }

    /// Turn a display's HDR on or off, as Windows' Settings does: where
    /// Windows offers HDR on it, as on our own driver's displays from Windows
    /// 11 23H2.
    fn hdr(flag: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
        let arg = args.get(1).ok_or("Missing display index.")?;
        let index = arg
            .parse::<u32>()
            .map_err(|_| format!("Invalid display index '{arg}'."))?;
        let on = match args.get(2).map(String::as_str) {
            Some("on") => true,
            Some("off") => false,
            Some(other) => return Err(format!("Invalid HDR setting '{other}': use on or off.")),
            None => return Err("Missing HDR setting: on or off.".into()),
        };
        let driver = chosen(flag);
        let displays = driver.displays().map_err(text)?;
        let display = displays
            .iter()
            .find(|display| display.index == index)
            .ok_or_else(|| text(Error::NotFound(index)))?;
        if !topology::may_arrange() {
            return Err(text(Error::NoDesktop));
        }
        if !display.active || display.device_name.is_empty() {
            return Err(format!(
                "Display index {index} is off; 'vdd set' turns it on."
            ));
        }
        if display.hdr.is_none() {
            return Err(format!(
                "Windows offers no HDR on display index {index}; parsec-idd's displays have it \
                 from Windows 11 23H2."
            ));
        }
        let word = if on { "on" } else { "off" };
        if !vdd_core::display::set_hdr(&display.device_name, on) {
            return Err(format!(
                "Windows refused to turn HDR {word} on display index {index}."
            ));
        }
        println!("Display index {index} has HDR {word}.");
        Ok(0)
    }

    /// Who may read our own driver's displays straight from it: shown, or
    /// changed, which Windows leaves to an administrator.
    fn frames(args: &[String]) -> Result<i32, String> {
        let for_all = match args.get(1).map(String::as_str) {
            None => {
                println!(
                    "{}",
                    if direct::for_all() {
                        "Any program may read parsec-idd's displays straight from the driver."
                    } else {
                        "Only programs run as administrator may read parsec-idd's displays \
                         straight from the driver."
                    }
                );
                return Ok(0);
            }
            Some("all") => true,
            Some("admin") => false,
            Some(other) => return Err(format!("Invalid setting '{other}': use all or admin.")),
        };
        direct::set_for_all(for_all).map_err(|code| match code {
            ERROR_ACCESS_DENIED => "Run this as administrator.".to_string(),
            code => format!(
                "Can't save it ({}).",
                std::io::Error::from_raw_os_error(code as i32)
            ),
        })?;
        println!(
            "{}",
            if for_all {
                "Any program may now read parsec-idd's displays straight from the driver, the \
                 lock screen and Windows' permission prompts with them."
            } else {
                "Only programs run as administrator may now read parsec-idd's displays straight \
                 from the driver."
            }
        );
        if for_all {
            return Ok(0);
        }
        // What a program had opened it would see for as long as it's drawn in.
        let left = parsec_idd::renew_exposed();
        for index in &left {
            println!(
                "Warning: programs that read display {index} before may still see it. Set another \
                 mode for it, or remove it."
            );
        }
        Ok(i32::from(!left.is_empty()))
    }

    fn remove(flag: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
        let arg = args.get(1).map_or("", String::as_str);
        let all = arg == "all" || arg == "*";
        let index = if args.len() == 1 || all {
            None
        } else {
            Some(
                arg.parse::<u32>()
                    .map_err(|_| format!("Invalid display index '{arg}'."))?,
            )
        };

        let driver = chosen(flag);
        let displays = driver.displays().map_err(text)?;
        if displays.is_empty() {
            println!("{} has no displays.", driver.kind().name());
            return Ok(0);
        }

        if all {
            // Newest first, which keeps the layout Windows saved for the
            // whole set. One failure does not strand the rest.
            let mut failed = 0;
            for display in displays.iter().rev() {
                if driver.remove(display.index).is_err() {
                    failed += 1;
                    println!(
                        "Warning: failed to remove display at index {}.",
                        display.index
                    );
                }
            }
            if failed > 0 {
                println!(
                    "Removed {}/{} displays.",
                    displays.len() - failed,
                    displays.len()
                );
                return Ok(1);
            }
            println!("Removed all added displays.");
            return Ok(0);
        }

        let display = match index {
            None => displays.last(),
            Some(index) => displays.iter().find(|display| display.index == index),
        };
        let display = display.ok_or_else(|| text(Error::NotFound(index.unwrap_or_default())))?;
        // The others stay as they are, which Windows alone doesn't see to.
        removal::remove(&*driver, display.index, &DriverKind::ALL.map(self::driver))
            .map_err(text)?;
        println!("Removed display at index {}.", display.index);
        Ok(0)
    }

    /// Every display, or the one at an index. For Sunshine, their IDs and
    /// nothing else, for a script to take.
    fn list(flag: Option<DriverKind>, args: &[String], for_sunshine: bool) -> Result<i32, String> {
        let only = match args.get(1) {
            Some(arg) => Some(
                arg.parse::<u32>()
                    .map_err(|_| format!("Invalid display index '{arg}'."))?,
            ),
            None => None,
        };
        let kinds: Vec<DriverKind> = match flag {
            Some(kind) => vec![kind],
            None => DriverKind::ALL
                .into_iter()
                .filter(|&kind| installed(kind))
                .collect(),
        };
        // A display that isn't active is off, or on a desktop this session
        // doesn't see.
        let missing = if topology::on_the_screens() {
            "off"
        } else {
            "not on this desktop"
        };
        let mut count = 0;
        for kind in kinds {
            let driver = driver(kind);
            let mut displays = match driver.displays() {
                Ok(displays) => displays,
                Err(error) if flag.is_some() => return Err(text(error)),
                Err(_) => continue,
            };
            displays.retain(|display| only.is_none_or(|only| only == display.index));
            if for_sunshine {
                for id in displays
                    .iter()
                    .filter_map(|display| sunshine::id(&*driver, display.index))
                {
                    println!("{id}");
                    count += 1;
                }
                continue;
            }
            for display in &displays {
                println!("Index: {}", display.index);
                println!("  - Driver: {}", kind.name());
                println!("  - Device: {}", display.device_name);
                println!("  - Number: {}", display.number);
                println!("  - Name: {}", display.monitor_id);
                if let Some(name) = &display.monitor_name {
                    println!("  - Monitor name: {name}");
                }
                if let Some(id) = sunshine::id(&*driver, display.index) {
                    println!("  - Sunshine ID: {id}");
                }
                match display.mode {
                    Some(mode) if display.active => println!("  - Mode: {mode}"),
                    // The one our own driver holds for it.
                    Some(mode) => println!("  - Mode: {mode} ({missing})"),
                    None => println!("  - Mode: ({missing})"),
                }
                println!(
                    "  - Orientation: {} ({} degrees)",
                    display.orientation.name(),
                    display.orientation.degrees()
                );
                // Back when Windows starts: parsec-idd's say so each.
                if let Some(restore) = display.restore {
                    println!("  - Restore: {}", if restore { "on" } else { "off" });
                }
                // Where Windows offers HDR on it.
                if let Some(on) = display.hdr {
                    println!("  - HDR: {}", if on { "on" } else { "off" });
                }
            }
            count += displays.len();
        }
        match (count, only) {
            (0, Some(index)) => Err(text(Error::NotFound(index))),
            (0, None) if for_sunshine => Err("No virtual displays present.".into()),
            (0, None) => {
                println!("No virtual displays present.");
                Ok(0)
            }
            _ if for_sunshine => Ok(0),
            _ => Ok(count as i32),
        }
    }

    /// For Sunshine, the mode is what its client asks for, or its size at
    /// least, and a display that can't have it now, as on a locked PC, doesn't
    /// stop the stream.
    fn set(flag: Option<DriverKind>, args: &[String], for_sunshine: bool) -> Result<i32, String> {
        let arg_index = args.get(1).ok_or("Missing display index.")?;
        let arg_mode = match (args.len() > 2, for_sunshine) {
            (true, false) => args[2..].join(" "),
            (false, true) => sunshine::client_mode().ok_or(
                "Sunshine says no resolution and refresh rate: --sunshine is for commands that \
                 Sunshine runs.",
            )?,
            (true, true) => return Err("Give either a mode or --sunshine, not both.".into()),
            (false, false) => return Err("Missing resolution and/or refresh rate.".into()),
        };
        let index: u32 = arg_index
            .parse()
            .map_err(|_| format!("Invalid display index '{arg_index}'."))?;

        let driver = chosen(flag);
        let displays = driver.displays().map_err(text)?;
        if displays.is_empty() {
            return Err(format!("{} has no displays.", driver.kind().name()));
        }
        let display = find(&displays, index)?;
        let done = |mode: &str| println!("Display index {index} is set to '{mode}'.");
        if !for_sunshine {
            put(&*driver, display, &arg_mode)?;
            done(&arg_mode);
            return Ok(0);
        }
        match sunshine::fit(&arg_mode, |mode| put(&*driver, display, mode)) {
            Ok((mode, but)) => {
                if let Some(message) = but {
                    println!("Warning: {message}");
                }
                done(&mode);
            }
            Err(message) => println!("Warning: {message}"),
        }
        Ok(0)
    }

    fn find(displays: &[VirtualDisplay], index: u32) -> Result<&VirtualDisplay, String> {
        displays
            .iter()
            .find(|display| display.index == index)
            .ok_or_else(|| text(Error::NotFound(index)))
    }

    /// Put a display at the mode that `mode` says.
    fn put(driver: &dyn Driver, display: &VirtualDisplay, mode: &str) -> Result<(), String> {
        let change = ModeChange::parse(mode).ok_or("Nothing to do, recheck your syntax.")?;
        driver
            .set_mode(display, change)
            .map_err(|error| match error {
                Error::ModeRefused => {
                    format!("Failed to set, display mode '{mode}' is not supported.")
                }
                error => text(error),
            })
    }

    /// The largest custom mode, as v1 allowed: 8K.
    const MAX_CUSTOM_SIZE: (u32, u32) = (7680, 4320);

    /// Parsec VDD's custom modes and parent GPU: list them, or save them.
    fn custom(flag: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
        if flag == Some(DriverKind::Idd) {
            return Err("Custom modes and the parent GPU are Parsec VDD's.".into());
        }
        let mut modes = Vec::new();
        let mut clear = false;
        let mut parent = None;
        let mut words = args[1..].iter();
        while let Some(word) = words.next() {
            let parent_name = if word == "--parent" {
                Some(
                    words
                        .next()
                        .ok_or("Missing parent GPU: use auto, nvidia, amd or intel.")?
                        .as_str(),
                )
            } else {
                word.strip_prefix("--parent=")
            };
            if let Some(name) = parent_name {
                parent = Some(parent_vendor(name)?);
            } else if word.eq_ignore_ascii_case("clear") {
                clear = true;
            } else {
                modes.push(custom_mode(word)?);
            }
        }
        if clear && !modes.is_empty() {
            return Err("Give either modes or clear, not both.".into());
        }
        if modes.len() > parsec::MAX_CUSTOM_MODES {
            return Err(format!(
                "At most {} custom modes.",
                parsec::MAX_CUSTOM_MODES
            ));
        }

        if modes.is_empty() && !clear && parent.is_none() {
            let saved = parsec::custom_modes();
            println!("Custom modes, for the displays added after they're saved:");
            for slot in 0..parsec::MAX_CUSTOM_MODES {
                match saved.get(slot) {
                    Some(mode) => println!(
                        "  {}: {} x {} @ {} Hz",
                        slot + 1,
                        mode.width,
                        mode.height,
                        mode.hz
                    ),
                    None => println!("  {}: -", slot + 1),
                }
            }
            println!("{}", driver(DriverKind::Parsec).saved_gpu());
            return Ok(saved.len() as i32);
        }

        if clear || !modes.is_empty() {
            parsec::set_custom_modes(&modes).map_err(saving)?;
            if modes.is_empty() {
                println!("Removed the custom modes.");
            } else {
                println!(
                    "Saved {} custom mode(s), for the displays added from now on: remove one \
                     and add it again for it to have them.",
                    modes.len()
                );
            }
        }
        if let Some(vendor) = parent {
            parsec::set_parent_gpu_vendor(vendor).map_err(saving)?;
            match vendor {
                None => {
                    println!("Saved the parent GPU: Auto. It applies when the driver next starts.")
                }
                Some(id) => {
                    println!(
                        "Saved the parent GPU: {}.",
                        vendor::name(id).unwrap_or_default()
                    );
                    // And move the running displays to it now, as v1's app did.
                    let driver = driver(DriverKind::Parsec);
                    let gpus = gpu::list(driver.monitor_id());
                    let maker = u16::try_from(id).unwrap_or_default();
                    match driver.set_gpu(&GpuTarget::Maker(maker), &gpus) {
                        Ok(_) => {
                            let name = gpus
                                .iter()
                                .find(|gpu| gpu.vendor_id == id)
                                .map_or("it", |gpu| gpu.name.as_str());
                            println!("Virtual displays render on {name} now.");
                        }
                        Err(error) => {
                            println!("Virtual displays stay where they are for now: {error}")
                        }
                    }
                }
            }
        }
        Ok(0)
    }

    /// `WxH@R`, within v1's bounds.
    fn custom_mode(word: &str) -> Result<CustomMode, String> {
        let invalid = || format!("Invalid mode '{word}': use WxH@R, e.g 1920x1080@60.");
        let change = ModeChange::parse(word).ok_or_else(invalid)?;
        let ((width, height), hz) = change.size.zip(change.hz).ok_or_else(invalid)?;
        let (max_width, max_height) = MAX_CUSTOM_SIZE;
        if !(1..=max_width).contains(&width) || !(1..=max_height).contains(&height) || hz == 0 {
            return Err(format!(
                "Mode '{word}' is out of range: up to {max_width}x{max_height}."
            ));
        }
        Ok(CustomMode { width, height, hz })
    }

    /// `auto`, or a vendor by its name.
    fn parent_vendor(name: &str) -> Result<Option<u32>, String> {
        if name.eq_ignore_ascii_case("auto") {
            return Ok(None);
        }
        vendor::named(name)
            .map(|id| Some(u32::from(id)))
            .ok_or_else(|| format!("Invalid parent GPU '{name}': use auto, nvidia, amd or intel."))
    }

    fn saving(error: std::io::Error) -> String {
        match error.kind() {
            std::io::ErrorKind::PermissionDenied => {
                "Access denied: run it as administrator.".into()
            }
            std::io::ErrorKind::NotFound => text(Error::NotInstalled),
            _ => format!("Could not save: {error}"),
        }
    }

    fn set_gpu(flag: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
        let driver = chosen(flag);
        let gpus = gpu::list(driver.monitor_id());

        let Some(arg) = args.get(1) else {
            for gpu in &gpus {
                let mark = if gpu.renders {
                    " - renders the virtual displays"
                } else {
                    ""
                };
                println!(
                    "{}: {} ({:04X}:{:04X}){mark}",
                    gpu.index, gpu.name, gpu.vendor_id, gpu.device_id
                );
            }
            println!("{}", driver.saved_gpu());
            return Ok(0);
        };

        let target = if let Ok(index) = arg.parse::<usize>() {
            let gpu = gpus.iter().find(|gpu| gpu.index == index);
            GpuTarget::Gpu(
                gpu.cloned()
                    .ok_or_else(|| format!("GPU {index} is not found."))?,
            )
        } else if let Some(maker) = vendor::named(arg) {
            if !gpus.iter().any(|gpu| gpu.vendor_id == u32::from(maker)) {
                let name = vendor::name(u32::from(maker)).unwrap_or_default();
                return Err(format!("No {name} GPU is found."));
            }
            GpuTarget::Maker(maker)
        } else if arg.eq_ignore_ascii_case("auto") {
            GpuTarget::Auto
        } else if arg.eq_ignore_ascii_case("igpu") {
            GpuTarget::PowerSaving
        } else {
            return Err(format!("Invalid GPU '{arg}'."));
        };

        let applied = driver.set_gpu(&target, &gpus).map_err(text)?;
        let lasting = if applied.saved {
            "; the driver keeps this choice"
        } else {
            ", until the driver restarts"
        };
        let intended = match &target {
            GpuTarget::Gpu(gpu) => Some(gpu),
            GpuTarget::Maker(maker) => gpus.iter().find(|gpu| gpu.vendor_id == u32::from(*maker)),
            GpuTarget::Auto | GpuTarget::PowerSaving => None,
        };

        if !gpus.iter().any(|gpu| gpu.renders) {
            let name = intended.map_or("the GPU the driver picks", |gpu| gpu.name.as_str());
            println!("Virtual displays will render on {name}{lasting}.");
            return Ok(0);
        }

        // Windows takes the GPU as a preference: check where they went.
        std::thread::sleep(Duration::from_millis(500));
        let now = gpu::list(driver.monitor_id())
            .into_iter()
            .find(|gpu| gpu.renders);
        if let (Some(now), Some(intended)) = (&now, intended) {
            let moved = match &target {
                GpuTarget::Maker(maker) => now.vendor_id == u32::from(*maker),
                _ => now.luid == intended.luid,
            };
            if !moved {
                return Err(format!(
                    "Windows kept the virtual displays on {}.",
                    now.name
                ));
            }
        }
        let name = now
            .as_ref()
            .or(intended)
            .map_or("the GPU the driver picks", |gpu| gpu.name.as_str());
        println!("Virtual displays render on {name} now{lasting}.");
        Ok(0)
    }

    fn version(flag: Option<DriverKind>) -> Result<i32, String> {
        let kinds = flag.map_or(DriverKind::ALL.to_vec(), |kind| vec![kind]);
        for kind in kinds {
            let driver = driver(kind);
            let status = driver.status();
            println!("{}", driver.adapter_name());
            println!("- Status: {}", status.state);
            println!("- Version: {}", status.version.as_deref().unwrap_or("0.0"));
        }
        Ok(chosen(flag).status().state as i32)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A script's misspelt command must not pass for done.
        #[test]
        fn a_command_it_doesnt_know_fails() {
            assert_eq!(run(vec!["sett".into(), "0".into()]), FAILED);
            assert_eq!(run(vec!["help".into()]), 0);
        }
    }
}
