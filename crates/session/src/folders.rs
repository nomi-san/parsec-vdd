//! A person's folders, where the XDG specification puts them, and the
//! session's own.

use std::path::PathBuf;

/// The app's folder in the ones below.
const APP: &str = "parsec-display";

/// Where the session's sockets are: `$XDG_RUNTIME_DIR`, else
/// `/run/user/UID`, as a shell over SSH may lack the variable.
pub fn runtime() -> Option<PathBuf> {
    set("XDG_RUNTIME_DIR").or_else(|| {
        let uid = rustix::process::getuid().as_raw();
        Some(PathBuf::from(format!("/run/user/{uid}"))).filter(|path| path.is_dir())
    })
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config() -> Option<PathBuf> {
    set("XDG_CONFIG_HOME").or_else(|| below_home(".config"))
}

/// `$XDG_DATA_HOME`, else `~/.local/share`.
pub fn data() -> Option<PathBuf> {
    set("XDG_DATA_HOME").or_else(|| below_home(".local/share"))
}

/// The app's own folder for what it notes between sessions, `parsec-display`
/// in `$XDG_STATE_HOME`, else in `~/.local/state`.
pub fn state() -> Option<PathBuf> {
    set("XDG_STATE_HOME")
        .or_else(|| below_home(".local/state"))
        .map(|root| root.join(APP))
}

/// The folder a variable names. A relative path is to be passed over, by the
/// specification.
fn set(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn below_home(folder: &str) -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(folder))
}
