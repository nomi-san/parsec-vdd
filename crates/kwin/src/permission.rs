//! What lets `vdd` add displays on Plasma 6.3 to 6.7. There KWin keeps its
//! screencast from every program, unless a `.desktop` file whose `Exec` is
//! that program grants it. The package installs one; for a copy of `vdd` that
//! runs from anywhere else, `vdd` writes one in the person's own folder. From
//! Plasma 6.8 on, none is needed.

use std::io;
use std::path::{Path, PathBuf};

use vdd_core::settings::write_aside;
use vdd_session::folders;

const FILE: &str = "io.github.nomi_san.ParsecDisplay.vdd.desktop";

/// Grant this very program the screencast: the file written. KWin takes some
/// 2 s to notice it.
pub fn grant() -> io::Result<PathBuf> {
    // As KWin sees it, any link followed.
    let program = std::fs::read_link("/proc/self/exe")?;
    let entry = entry(&program).ok_or_else(|| {
        io::Error::other(format!(
            "{} is no path a .desktop file can hold: move it to a folder with a plain name",
            program.display()
        ))
    })?;
    let folder = folders::data()
        .ok_or_else(|| io::Error::other("this user has no home folder"))?
        .join("applications");
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(FILE);
    write_aside(&folder, &path, &entry)?;
    Ok(path)
}

/// The file for a program at `path`: none where its path can't be written in
/// one as it is.
fn entry(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let escaped = ['"', '\\', '`', '$', '%'];
    if path.contains(escaped) || path.contains(char::is_control) {
        return None;
    }
    let exec = if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path.to_string()
    };
    Some(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ParsecDisplay (vdd)\n\
         Comment=Lets vdd add virtual displays on Plasma 6.3 to 6.7\n\
         Exec={exec}\n\
         NoDisplay=true\n\
         X-KDE-Wayland-Interfaces=zkde_screencast_unstable_v1\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_program_as_kwin_reads_it() {
        let exec = |path: &str| {
            let entry = entry(Path::new(path))?;
            let line = entry.lines().find_map(|line| line.strip_prefix("Exec="));
            line.map(str::to_string)
        };
        assert_eq!(exec("/usr/bin/vdd").as_deref(), Some("/usr/bin/vdd"));
        assert_eq!(
            exec("/home/me/My apps/vdd").as_deref(),
            Some("\"/home/me/My apps/vdd\"")
        );
        for odd in ["/a$b/vdd", "/a%20b/vdd", "/a\"b/vdd", "/a\nExec=x/vdd"] {
            assert_eq!(exec(odd), None, "{odd:?}");
        }
    }
}
