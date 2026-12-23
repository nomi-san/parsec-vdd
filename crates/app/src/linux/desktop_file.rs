//! The app's `.desktop` file, its entry in the desktop's menu. GNOME takes a
//! window's name and icon from there alone. A package installs one; for a copy
//! that runs from a folder, the app writes its own in the person's.

use std::io;
use std::path::Path;

use vdd_core::settings::write_aside;
use vdd_session::{entry, folders};

use super::APP;
use crate::assets;

/// The one that packages install.
const PACKAGED: &str =
    include_str!("../../../../setup/linux/io.github.nomi_san.ParsecDisplay.desktop");
/// In those the app wrote: any other in the person's folder is their own.
const OURS: &str = "X-ParsecDisplay-Copy=true";

/// Write it for this very program where there is none, and take it away again
/// where there is a package's, which it would hide. GNOME notices within some
/// 5 s, for a window that is open too.
pub fn settle() -> io::Result<()> {
    let Some(data) = folders::data() else {
        return Ok(());
    };
    let folder = data.join("applications");
    let path = folder.join(format!("{APP}.desktop"));
    let there = std::fs::read_to_string(&path).ok();
    if there.as_deref().is_some_and(|text| !is_ours(text)) {
        return Ok(());
    }
    if installed() {
        return there.map_or(Ok(()), |_| std::fs::remove_file(&path));
    }
    let program = std::fs::read_link("/proc/self/exe")?;
    let own = data.join("parsec-display");
    let icon = own.join("icon.png");
    let Some(wanted) = for_program(&program, &icon) else {
        return Err(io::Error::other(format!(
            "{} is no path it can hold",
            program.display()
        )));
    };
    if there.as_deref() == Some(wanted.as_str()) && icon.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&own)?;
    std::fs::write(&icon, assets::icon_png())?;
    std::fs::create_dir_all(&folder)?;
    write_aside(&folder, &path, &wanted)
}

fn is_ours(text: &str) -> bool {
    text.lines().any(|line| line == OURS)
}

/// Whether the system has one, so a package's.
fn installed() -> bool {
    let folders = std::env::var_os("XDG_DATA_DIRS").filter(|folders| !folders.is_empty());
    let folders = folders.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::env::split_paths(&folders)
        .any(|folder| folder.join(format!("applications/{APP}.desktop")).exists())
}

/// The packages' for a program anywhere else: none where its path can't be
/// written in one. Without the program, it's no longer in the menu.
fn for_program(program: &Path, icon: &Path) -> Option<String> {
    let exec = entry::exec(program)?;
    let (program, icon) = (program.to_str()?, icon.to_str()?);
    let line = |line: &str| match line.split_once('=') {
        Some(("Exec", _)) => format!("Exec={exec}\nTryExec={program}\n"),
        Some(("Icon", _)) => format!("Icon={icon}\n"),
        _ => format!("{line}\n"),
    };
    let lines: String = PACKAGED.lines().map(line).collect();
    Some(format!("{lines}{OURS}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_the_packages_but_for_where_things_are() {
        let of = |program: &str| for_program(Path::new(program), Path::new("/d/icon.png"));
        let entry = of("/my apps/ParsecDisplay").unwrap();
        assert!(entry.contains("\nExec=\"/my apps/ParsecDisplay\"\n"));
        assert!(entry.contains("\nTryExec=/my apps/ParsecDisplay\n"));
        assert!(entry.contains("\nIcon=/d/icon.png\n"));
        assert!(entry.contains("\nName=ParsecDisplay\n"));
        assert!(!entry.contains("/usr/bin"));
        assert!(is_ours(&entry) && !is_ours(PACKAGED));
        assert_eq!(of("/a%b/ParsecDisplay"), None);
    }
}
