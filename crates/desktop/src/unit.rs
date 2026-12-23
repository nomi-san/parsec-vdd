//! The systemd unit that starts `vdd` at each sign-in. A package brings one,
//! which `vdd service install` turns on. Where there is none, it writes one
//! for the person alone.

use std::path::{Path, PathBuf};

use vdd_session::folders;

pub const NAME: &str = "parsec-display.service";

/// Where the person's own is. It hides a package's.
pub fn own() -> Option<PathBuf> {
    folders::config().map(|config| config.join("systemd/user").join(NAME))
}

/// One for the `vdd` at `program`: none where its path can't be in one.
pub fn text(program: &Path) -> Option<String> {
    let program = quoted(program)?;
    Some(format!(
        "[Unit]\n\
         Description=ParsecDisplay's virtual displays\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         ExecStart={program} service run --restore\n\
         Restart=on-failure\n\
         RestartSec=1\n\
         \n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    ))
}

/// Whether the person's own starts another `vdd` than the one at `program`: a
/// copy in a folder, say, that was moved since or gave way to a package.
pub fn starts_another(program: &Path) -> bool {
    let own = own().and_then(|path| std::fs::read_to_string(path).ok());
    own.is_some_and(|unit| program_of(&unit).is_some_and(|started| started != program))
}

/// The program that a unit starts.
fn program_of(unit: &str) -> Option<&Path> {
    let command = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))?;
    let program = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => command.split(' ').next(),
    };
    program.map(Path::new)
}

/// A path as a unit takes it, in quotes where it has spaces: none where it
/// holds what is read as something else there.
fn quoted(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let read_otherwise = ['"', '\'', '\\', '$', '%', ';'];
    if path.contains(read_otherwise) || path.contains(char::is_control) {
        return None;
    }
    Some(if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_program_as_systemd_reads_it() {
        for path in ["/usr/bin/vdd", "/a b/vdd"] {
            let unit = text(Path::new(path)).unwrap();
            assert_eq!(program_of(&unit), Some(Path::new(path)));
        }
        let spaced = text(Path::new("/a b/vdd")).unwrap();
        assert!(spaced.contains("\nExecStart=\"/a b/vdd\" service run --restore\n"));
        for odd in ["/a%h/vdd", "/a$b/vdd", "/a'b/vdd", "/a\"b/vdd", "/a\nb/vdd"] {
            assert_eq!(text(Path::new(odd)), None, "{odd:?}");
        }
        assert_eq!(program_of("[Service]\nType=oneshot\n"), None);
    }

    #[test]
    fn is_what_a_package_brings() {
        let packaged = include_str!("../../../setup/linux/parsec-display.service");
        assert_eq!(text(Path::new("/usr/bin/vdd")).as_deref(), Some(packaged));
    }
}
