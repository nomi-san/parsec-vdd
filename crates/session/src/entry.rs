//! `.desktop` files, as much of them as this project writes.

use std::path::Path;

/// A program as the `Exec` of one names it, in quotes where its path has
/// spaces: none where the path holds what is read as something else there.
pub fn exec(program: &Path) -> Option<String> {
    let path = program.to_str()?;
    let read_otherwise = ['"', '\\', '`', '$', '%'];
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
    fn names_a_program_as_desktops_read_it() {
        let exec = |path: &str| exec(Path::new(path));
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
