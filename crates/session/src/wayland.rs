//! Wayland's framing: requests and events made of a few numbers and strings,
//! over the compositor's socket. By hand: KDE's description of its screencast
//! interface has another licence than this project, and a handful of requests
//! needs no code generator.

use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Instant;

use crate::{Fault, Socket, folders};

/// A message's fixed part: the object, then its size and its opcode.
const HEADER: usize = 8;

/// A connection to a compositor.
#[derive(Debug)]
pub struct Wire {
    socket: Socket,
    /// The compositor's name, for a person.
    other: &'static str,
    next: u32,
}

/// What an object of the compositor's says.
#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub object: u32,
    pub opcode: u16,
    pub body: Vec<u8>,
}

impl Wire {
    /// Over a stream to the compositor that people know as `other`.
    pub fn new(stream: UnixStream, other: &'static str) -> Result<Self, Fault> {
        Ok(Self {
            socket: Socket::new(stream).map_err(|error| lost(other, &error))?,
            other,
            // Object 1 is the connection itself.
            next: 2,
        })
    }

    /// An id for a new object. Each is one more than the last, as the
    /// compositor takes no other.
    pub fn allocate(&mut self) -> u32 {
        let id = self.next;
        self.next += 1;
        id
    }

    pub fn send(&mut self, object: u32, opcode: u16, args: &Args) -> Result<(), Fault> {
        let message = self.message(object, opcode, args)?;
        self.write(&message)
    }

    /// Several at once, so that the compositor does nothing else between them.
    pub fn send_all(&mut self, requests: &[(u32, u16, Args)]) -> Result<(), Fault> {
        let mut messages = Vec::new();
        for (object, opcode, args) in requests {
            messages.extend(self.message(*object, *opcode, args)?);
        }
        self.write(&messages)
    }

    /// The same, and give the compositor `file`, which has no place among the
    /// arguments.
    pub fn send_with(
        &mut self,
        object: u32,
        opcode: u16,
        args: &Args,
        file: BorrowedFd<'_>,
    ) -> Result<(), Fault> {
        let message = self.message(object, opcode, args)?;
        self.socket
            .write_with(&message, file)
            .map_err(|error| lost(self.other, &error))
    }

    fn write(&mut self, messages: &[u8]) -> Result<(), Fault> {
        self.socket
            .write(messages)
            .map_err(|error| lost(self.other, &error))
    }

    fn message(&self, object: u32, opcode: u16, args: &Args) -> Result<Vec<u8>, Fault> {
        let size = u16::try_from(HEADER + args.0.len())
            .map_err(|_| Fault::Refused(format!("That's too long for {}.", self.other)))?;
        let mut message = object.to_ne_bytes().to_vec();
        let packed = u32::from(size) << 16 | u32::from(opcode);
        message.extend_from_slice(&packed.to_ne_bytes());
        message.extend_from_slice(&args.0);
        Ok(message)
    }

    /// The next event of what has come, if it's all there.
    pub fn event(&mut self) -> Result<Option<Event>, Fault> {
        let mut header = Reader::new(self.socket.pending());
        let (Some(object), Some(packed)) = (header.u32(), header.u32()) else {
            return Ok(None);
        };
        let size = (packed >> 16) as usize;
        if size < HEADER {
            let other = self.other;
            return Err(Fault::Lost(format!("{other} sent what is no message")));
        }
        if self.socket.pending().len() < size {
            return Ok(None);
        }
        let mut body = self.socket.take(size);
        body.drain(..HEADER);
        Ok(Some(Event {
            object,
            opcode: packed as u16,
            body,
        }))
    }

    /// Wait until `deadline` for more to come: false when nothing did.
    pub fn read(&mut self, deadline: Instant) -> Result<bool, Fault> {
        self.socket
            .read(deadline)
            .map_err(|error| lost(self.other, &error))
    }
}

/// The connection failed.
fn lost(other: &str, error: &std::io::Error) -> Fault {
    Fault::Lost(format!("{other} is gone ({error})"))
}

impl AsFd for Wire {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

/// A message's arguments, being written.
#[derive(Debug, Default, Clone)]
pub struct Args(Vec<u8>);

impl Args {
    /// A number, or an object by its id.
    pub fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_ne_bytes());
        self
    }

    pub fn i32(self, value: i32) -> Self {
        self.u32(value.cast_unsigned())
    }

    /// A number with a fraction of 256ths.
    pub fn fixed(self, value: f64) -> Self {
        self.i32((value * 256.0).round() as i32)
    }

    pub fn string(self, text: &str) -> Self {
        let mut args = self.u32(u32::try_from(text.len() + 1).unwrap_or(u32::MAX));
        args.0.extend_from_slice(text.as_bytes());
        // Ended by a zero, then up to a multiple of 4.
        args.0.push(0);
        args.0.resize(args.0.len().next_multiple_of(4), 0);
        args
    }
}

/// A message's arguments, being read: none where it holds no more.
#[derive(Debug, Clone)]
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        let (word, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u32::from_ne_bytes(*word))
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(u32::cast_signed)
    }

    pub fn fixed(&mut self) -> Option<f64> {
        self.i32().map(|value| f64::from(value) / 256.0)
    }

    pub fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        let text = self.0.get(..len.checked_sub(1)?)?;
        self.0 = self.0.get(len.next_multiple_of(4)..)?;
        Some(String::from_utf8_lossy(text).into_owned())
    }
}

/// The sockets a compositor of this user's session may be at: the one
/// `$WAYLAND_DISPLAY` names, else every one there is, as a shell over SSH
/// lacks the variable.
pub fn sockets() -> Vec<PathBuf> {
    let folder = folders::runtime();
    if let Some(named) = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty()) {
        let named = PathBuf::from(named);
        return match folder {
            Some(folder) if named.is_relative() => vec![folder.join(named)],
            _ => vec![named],
        };
    }
    let mut found: Vec<PathBuf> = folder
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("wayland-")
                .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
impl Args {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[test]
    fn reads_what_it_writes() {
        let args = Args::default()
            .u32(7)
            .string("abc")
            .string("abcd")
            .i32(-3)
            .fixed(1.5);
        assert_eq!(args.bytes().len() % 4, 0);
        let mut read = Reader::new(args.bytes());
        assert_eq!(read.u32(), Some(7));
        assert_eq!(read.string().as_deref(), Some("abc"));
        assert_eq!(read.string().as_deref(), Some("abcd"));
        assert_eq!(read.i32(), Some(-3));
        assert_eq!(read.fixed(), Some(1.5));
        assert_eq!(read.u32(), None);
        // A length past the end is no string, and neither is none at all.
        assert_eq!(Reader::new(&[9, 0, 0, 0, b'x', 0, 0, 0]).string(), None);
        assert_eq!(Reader::new(&[0, 0, 0, 0]).string(), None);
    }

    #[test]
    fn takes_an_event_once_all_of_it_came() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(near, "It").unwrap();
        let soon = || Instant::now() + Duration::from_millis(20);
        let mut message = 5u32.to_ne_bytes().to_vec();
        message.extend_from_slice(&(12u32 << 16 | 3).to_ne_bytes());
        message.extend_from_slice(&42u32.to_ne_bytes());
        far.write_all(&message[..10]).unwrap();
        wire.read(soon()).unwrap();
        assert_eq!(wire.event(), Ok(None));
        far.write_all(&message[10..]).unwrap();
        wire.read(soon()).unwrap();
        let event = wire.event().unwrap().unwrap();
        assert_eq!((event.object, event.opcode), (5, 3));
        assert_eq!(Reader::new(&event.body).u32(), Some(42));
        assert_eq!(wire.event(), Ok(None));
        drop(far);
        let gone = wire.read(soon()).unwrap_err();
        assert!(matches!(&gone, Fault::Lost(why) if why.starts_with("It is gone")));
    }

    #[test]
    fn sends_several_as_one() {
        let (near, far) = UnixStream::pair().unwrap();
        let mut near = Wire::new(near, "It").unwrap();
        let mut far = Wire::new(far, "It").unwrap();
        let args = |number| Args::default().u32(number);
        near.send_all(&[(2, 0, args(7)), (3, 1, Args::default())])
            .unwrap();
        let soon = Instant::now() + Duration::from_millis(20);
        assert!(far.read(soon).unwrap());
        let mut next = || far.event().unwrap();
        let first = next().unwrap();
        assert_eq!((first.object, first.opcode), (2, 0));
        assert_eq!(Reader::new(&first.body).u32(), Some(7));
        assert_eq!(
            next().map(|event| (event.object, event.opcode)),
            Some((3, 1))
        );
        assert_eq!(next(), None);
    }

    #[test]
    fn numbers_objects_one_after_another() {
        let (near, _far) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(near, "It").unwrap();
        assert_eq!([wire.allocate(), wire.allocate()], [2, 3]);
    }
}
