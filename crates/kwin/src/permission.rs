//! What KWin keeps from programs on Plasma 6.3 to 6.7: adding displays, and
//! pictures of them. It asks for a `.desktop` file whose `Exec` is the program
//! and that grants it the interface. The package installs them; for a copy that
//! runs from anywhere else, the program writes one in the person's own folder.
//! From Plasma 6.8 on, none is needed.

use std::io;
use std::path::{Path, PathBuf};

use vdd_core::settings::write_aside;
use vdd_session::{entry, folders};

/// What a program wants, each in a file of its own, as each is another
/// program's: `vdd` adds the displays, and the app takes the pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Displays,
    Pictures,
}

impl Grant {
    fn file(self) -> &'static str {
        match self {
            Self::Displays => "io.github.nomi_san.ParsecDisplay.vdd.desktop",
            Self::Pictures => "io.github.nomi_san.ParsecDisplay.app.desktop",
        }
    }

    /// Its name, what it's for, and the line that grants it.
    fn words(self) -> [&'static str; 3] {
        match self {
            Self::Displays => [
                "ParsecDisplay (vdd)",
                "Lets vdd add virtual displays on Plasma 6.3 to 6.7",
                "X-KDE-Wayland-Interfaces=zkde_screencast_unstable_v1",
            ],
            Self::Pictures => [
                "ParsecDisplay (screenshots)",
                "Lets ParsecDisplay take screenshots on Plasma 6.3 to 6.7",
                "X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2",
            ],
        }
    }
}

/// Grant this very program what it wants: the file written. KWin takes some
/// 2 s to notice it.
pub fn grant(what: Grant) -> io::Result<PathBuf> {
    // As KWin sees it, any link followed.
    let program = std::fs::read_link("/proc/self/exe")?;
    let entry = entry(&program, what).ok_or_else(|| {
        io::Error::other(format!(
            "{} is no path a .desktop file can hold: move it to a folder with a plain name",
            program.display()
        ))
    })?;
    let folder = folders::data()
        .ok_or_else(|| io::Error::other("this user has no home folder"))?
        .join("applications");
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(what.file());
    write_aside(&folder, &path, &entry)?;
    Ok(path)
}

/// The file for a program at `path`: none where its path can't be written in
/// one as it is.
fn entry(path: &Path, what: Grant) -> Option<String> {
    let exec = entry::exec(path)?;
    let [name, comment, line] = what.words();
    Some(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment={comment}\n\
         Exec={exec}\n\
         NoDisplay=true\n\
         {line}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_each_program_its_own() {
        let vdd = entry(Path::new("/a b/vdd"), Grant::Displays).unwrap();
        assert!(vdd.contains("\nExec=\"/a b/vdd\"\n"));
        assert!(vdd.ends_with("\nX-KDE-Wayland-Interfaces=zkde_screencast_unstable_v1\n"));
        let app = entry(Path::new("/a/ParsecDisplay"), Grant::Pictures).unwrap();
        assert!(app.contains("\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n"));
        assert_ne!(Grant::Displays.file(), Grant::Pictures.file());
        // A package's: the app's own entry grants it the pictures.
        let packaged =
            include_str!("../../../setup/linux/io.github.nomi_san.ParsecDisplay.vdd.desktop");
        let vdd = entry(Path::new("/usr/bin/vdd"), Grant::Displays).unwrap();
        assert_eq!(vdd, packaged);
        let packaged =
            include_str!("../../../setup/linux/io.github.nomi_san.ParsecDisplay.desktop");
        let [.., line] = Grant::Pictures.words();
        assert!(packaged.lines().any(|one| one == line));
        assert_eq!(entry(Path::new("/a$b/vdd"), Grant::Displays), None);
    }
}
