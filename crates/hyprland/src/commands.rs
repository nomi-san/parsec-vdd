//! What Hyprland is told over its own socket, as `hyprctl` tells it: words,
//! one request to a connection, which it closes after its answer.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use vdd_session::Fault;

/// How long Hyprland may take to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// What it answers when it did what it was asked.
const DONE: &str = "ok";

/// The socket of one Hyprland.
#[derive(Debug, Clone)]
pub struct Commands(pub PathBuf);

impl Commands {
    /// Its version, such as `0.57.2`.
    pub fn version(&self) -> Result<String, Fault> {
        let about = self.ask("/version")?;
        let mut words = about.split_whitespace();
        match (words.next(), words.next()) {
            (Some("Hyprland"), Some(version)) => Ok(version.trim_start_matches('v').to_string()),
            _ => Err(Fault::Refused("Hyprland does not say its version.".into())),
        }
    }

    pub fn add(&self, output: &str) -> Result<(), Fault> {
        self.tell(&format!("/output create headless {output}"))
    }

    pub fn remove(&self, output: &str) -> Result<(), Fault> {
        self.tell(&format!("/output remove {output}"))
    }

    /// Where the pointer is on the desktop.
    pub fn pointer(&self) -> Option<(i32, i32)> {
        let place = self.ask("/cursorpos").ok()?;
        let (x, y) = place.trim().split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    }

    /// Put the pointer there. What does it is a line of Lua from 0.57 on, and
    /// a word of its own before; 0.55 and 0.56 take the one that the person's
    /// configuration is written in.
    pub fn point(&self, (x, y): (i32, i32)) -> Result<(), Fault> {
        self.tell(&format!(
            "/dispatch hl.dsp.cursor.move({{ x = {x}, y = {y} }})"
        ))
        .or_else(|_| self.tell(&format!("/dispatch movecursor {x} {y}")))
    }

    fn tell(&self, words: &str) -> Result<(), Fault> {
        let answer = self.ask(words)?;
        match answer.trim() {
            DONE => Ok(()),
            why => Err(Fault::Refused(format!("Hyprland answers '{why}'."))),
        }
    }

    /// The words are to go at once: Hyprland does nothing else until they are
    /// there.
    fn ask(&self, words: &str) -> Result<String, Fault> {
        let mut answer = Vec::new();
        let asked = UnixStream::connect(&self.0).and_then(|mut socket| {
            socket.set_read_timeout(Some(ANSWER))?;
            socket.set_write_timeout(Some(ANSWER))?;
            socket.write_all(words.as_bytes())?;
            socket.read_to_end(&mut answer)
        });
        match asked {
            Ok(_) => Ok(String::from_utf8_lossy(&answer).into_owned()),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Err(Fault::Refused("Hyprland gave no answer.".into()))
            }
            Err(error) => Err(Fault::Lost(format!("Hyprland is gone ({error})"))),
        }
    }
}
