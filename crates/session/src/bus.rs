//! The session's message bus (D-Bus), as much of it as ParsecDisplay needs:
//! calls and their answers, a name of our own, answering the calls made to
//! it, and signals.
//!
//! By hand: what's needed is a few calls on a few interfaces, where a client
//! library brings an executor and a code generator. The tests hold the
//! marshalling to what systemd's `busctl` sends.

use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::{Duration, Instant};

use crate::{Socket, folders};

/// The bus itself, as a peer.
pub const DAEMON: Peer<'static> = Peer {
    name: "org.freedesktop.DBus",
    path: "/org/freedesktop/DBus",
    interface: "org.freedesktop.DBus",
};
/// Nobody has the name a call went to, and the bus knows no program that
/// would take it.
pub const UNKNOWN_SERVICE: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
/// The program with the name has no such interface or method.
pub const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
/// It can't read what the call says.
pub const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
/// The name [`Fault::Refused`] has when the answer didn't come in time.
pub const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";

/// How long the bus itself may take to answer.
const DAEMON_WITHIN: Duration = Duration::from_secs(5);
/// A message's fixed part.
const HEADER: usize = 16;
/// The largest message taken: far past any here, and no reason to run out of
/// memory.
const LARGEST: usize = 1 << 20;

const CALL: u8 = 1;
const RETURN: u8 = 2;
const ERROR: u8 = 3;
const SIGNAL: u8 = 4;

/// The flag of a message that wants no answer.
const NO_ANSWER: u8 = 1;

// The header's fields, by their codes.
const PATH: u8 = 1;
const INTERFACE: u8 = 2;
const MEMBER: u8 = 3;
const ERROR_NAME: u8 = 4;
const REPLY_SERIAL: u8 = 5;
const DESTINATION: u8 = 6;
const SENDER: u8 = 7;
const SIGNATURE: u8 = 8;
const FILES: u8 = 9;

/// Whom a call goes to: the name, its object, and the interface there.
#[derive(Debug, Clone, Copy)]
pub struct Peer<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
}

/// Why a call has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// An error came back: its name, and what it says to a person.
    Refused { name: String, text: String },
    /// The connection is gone, or was never there.
    Lost(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused { name, text } if text.is_empty() => f.write_str(name),
            Self::Refused { text, .. } => f.write_str(text),
            Self::Lost(why) => write!(f, "the session's message bus is gone ({why})"),
        }
    }
}

impl std::error::Error for Fault {}

fn lost(error: io::Error) -> Fault {
    Fault::Lost(error.to_string())
}

/// A message that came in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    kind: u8,
    flags: u8,
    serial: u32,
    reply_to: Option<u32>,
    error: Option<String>,
    sender: Option<String>,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub signature: String,
    pub body: Vec<u8>,
}

impl Message {
    /// A call, which its sender waits on unless it said otherwise.
    pub fn is_call(&self) -> bool {
        self.kind == CALL
    }

    /// Whether it's a call or a signal of this member of this interface. A
    /// call may leave its interface out.
    pub fn is(&self, interface: &str, member: &str) -> bool {
        self.member.as_deref() == Some(member)
            && self.interface.as_deref().is_none_or(|i| i == interface)
    }

    /// Who sent it, by the bus' own name for the connection.
    pub fn sender(&self) -> Option<&str> {
        self.sender.as_deref()
    }
}

/// A connection to the session's bus.
#[derive(Debug)]
pub struct Bus {
    socket: Socket,
    serial: u32,
    /// What came while an answer was waited for.
    waiting: VecDeque<Message>,
    /// The bus passes files on.
    files: bool,
}

impl Bus {
    /// Connect to the bus `$DBUS_SESSION_BUS_ADDRESS` names, else the one in
    /// the runtime folder, as a shell over SSH may lack the variable.
    pub fn open() -> Result<Self, Fault> {
        let stream = match std::env::var("DBUS_SESSION_BUS_ADDRESS") {
            Ok(addresses) => connect(&addresses)
                .ok_or_else(|| Fault::Lost(format!("no way to reach it at {addresses}")))?,
            Err(_) => folders::runtime()
                .map(|folder| UnixStream::connect(folder.join("bus")))
                .ok_or_else(|| Fault::Lost("no session of this user's is running".into()))?,
        }
        .map_err(lost)?;
        Self::over(stream)
    }

    /// The same over a connected stream.
    fn over(stream: UnixStream) -> Result<Self, Fault> {
        let mut bus = Self::plain(stream)?;
        bus.authenticate()?;
        // The bus takes no other call before this one.
        bus.call(DAEMON, "Hello", &Out::default(), DAEMON_WITHIN)?;
        Ok(bus)
    }

    fn plain(stream: UnixStream) -> Result<Self, Fault> {
        Ok(Self {
            socket: Socket::new(stream).map_err(lost)?,
            serial: 0,
            waiting: VecDeque::new(),
            files: false,
        })
    }

    /// Two connections, each the other's other end with no bus between them,
    /// for tests.
    #[cfg(any(test, feature = "fake"))]
    pub fn pair() -> Result<(Self, Self), Fault> {
        let (near, far) = UnixStream::pair().map_err(lost)?;
        Ok((Self::plain(near)?, Self::plain(far)?))
    }

    /// The handshake. The bus knows the user by the socket; what is said here
    /// only has to agree.
    fn authenticate(&mut self) -> Result<(), Fault> {
        let uid = rustix::process::getuid().as_raw().to_string();
        let hex: String = uid.bytes().map(|byte| format!("{byte:02x}")).collect();
        let line = self.handshake(&format!("\0AUTH EXTERNAL {hex}\r\n"))?;
        if !line.starts_with("OK ") {
            return Err(Fault::Lost(format!("it refused us: {}", line.trim())));
        }
        let line = self.handshake("NEGOTIATE_UNIX_FD\r\n")?;
        self.files = line.starts_with("AGREE_UNIX_FD");
        self.socket.write(b"BEGIN\r\n").map_err(lost)
    }

    /// Say a line, and hear the one that answers it.
    fn handshake(&mut self, line: &str) -> Result<String, Fault> {
        self.socket.write(line.as_bytes()).map_err(lost)?;
        let deadline = Instant::now() + DAEMON_WITHIN;
        loop {
            if let Some(end) = self.socket.pending().iter().position(|b| *b == b'\n') {
                let line = self.socket.take(end + 1);
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
            if !self.socket.read(deadline).map_err(lost)? {
                return Err(Fault::Lost("no answer to the handshake".into()));
            }
        }
    }

    /// Call a method and wait for its answer, at most `within`: its body. What
    /// else comes meanwhile waits for [`Self::take`].
    pub fn call(
        &mut self,
        to: Peer<'_>,
        member: &str,
        body: &Out,
        within: Duration,
    ) -> Result<Vec<u8>, Fault> {
        self.call_with(to, member, body, None, within)
    }

    /// The same, giving the other end `file`, which `body` has as its
    /// [`Out::file`].
    pub fn call_with(
        &mut self,
        to: Peer<'_>,
        member: &str,
        body: &Out,
        file: Option<BorrowedFd<'_>>,
        within: Duration,
    ) -> Result<Vec<u8>, Fault> {
        if file.is_some() && !self.files {
            return Err(Fault::Lost("it passes no files on".into()));
        }
        let deadline = Instant::now() + within;
        let fields = [
            (PATH, "o", to.path),
            (INTERFACE, "s", to.interface),
            (MEMBER, "s", member),
            (DESTINATION, "s", to.name),
        ];
        let serial = self.send(CALL, &fields, None, body, file)?;
        self.answer_to(serial, to.name, deadline)
    }

    /// Make calls that say nothing more, all in one go: the other end has the
    /// last of them before it turns to anything but calls. Their answers, in
    /// the same order.
    pub fn call_at_once(
        &mut self,
        calls: &[(Peer<'_>, &str)],
        within: Duration,
    ) -> Result<Vec<Result<Vec<u8>, Fault>>, Fault> {
        let deadline = Instant::now() + within;
        let mut messages = Vec::new();
        let mut serials = Vec::new();
        for (to, member) in calls {
            let fields = [
                (PATH, "o", to.path),
                (INTERFACE, "s", to.interface),
                (MEMBER, "s", member),
                (DESTINATION, "s", to.name),
            ];
            let serial = self.next_serial();
            messages.extend(marshal(CALL, 0, serial, &fields, None, &Out::default()));
            serials.push(serial);
        }
        self.socket.write(&messages).map_err(lost)?;
        let mut answers = Vec::new();
        for (serial, (to, _)) in serials.into_iter().zip(calls) {
            match self.answer_to(serial, to.name, deadline) {
                Err(Fault::Lost(why)) => return Err(Fault::Lost(why)),
                answer => answers.push(answer),
            }
        }
        Ok(answers)
    }

    /// Wait for the answer to the call with this number.
    fn answer_to(&mut self, serial: u32, name: &str, deadline: Instant) -> Result<Vec<u8>, Fault> {
        let is = |message: &Message| message.reply_to == Some(serial);
        // It may have come while the answer to another was waited for.
        let came = self.waiting.iter().position(is);
        let message = match came.and_then(|at| self.waiting.remove(at)) {
            Some(message) => message,
            None => loop {
                match self.parse()? {
                    Some(message) if is(&message) => break message,
                    Some(message) => self.waiting.push_back(message),
                    None if self.socket.read(deadline).map_err(lost)? => {}
                    None => {
                        return Err(Fault::Refused {
                            name: NO_REPLY.into(),
                            text: format!("{name} gave no answer"),
                        });
                    }
                }
            },
        };
        if message.kind == RETURN {
            return Ok(message.body);
        }
        Err(Fault::Refused {
            text: In::new(&message.body).string().unwrap_or_default().into(),
            name: message.error.unwrap_or_default(),
        })
    }

    /// Take `name` on the bus: false when another program has it.
    pub fn own(&mut self, name: &str) -> Result<bool, Fault> {
        const DO_NOT_QUEUE: u32 = 4;
        const OWNER: u32 = 1;
        const ALREADY: u32 = 4;
        let mut body = Out::default();
        body.string(name).u32(DO_NOT_QUEUE);
        let answer = self.call(DAEMON, "RequestName", &body, DAEMON_WITHIN)?;
        Ok(matches!(In::new(&answer).u32(), Some(OWNER | ALREADY)))
    }

    /// Give `name` back, so that the next call to it goes to a new program.
    pub fn give_up(&mut self, name: &str) -> Result<(), Fault> {
        let mut body = Out::default();
        body.string(name);
        self.call(DAEMON, "ReleaseName", &body, DAEMON_WITHIN)
            .map(drop)
    }

    /// Whether some program has `name` now.
    pub fn owned(&mut self, name: &str) -> Result<bool, Fault> {
        let mut body = Out::default();
        body.string(name);
        let answer = self.call(DAEMON, "NameHasOwner", &body, DAEMON_WITHIN)?;
        Ok(In::new(&answer).u32() == Some(1))
    }

    /// Have the bus pass on the signals that `rule` describes, as its own
    /// match rules do.
    pub fn listen(&mut self, rule: &str) -> Result<(), Fault> {
        let mut body = Out::default();
        body.string(rule);
        self.call(DAEMON, "AddMatch", &body, DAEMON_WITHIN)
            .map(drop)
    }

    /// Read what has come, once [`crate::wait`] says there is something.
    pub fn read(&mut self) -> Result<(), Fault> {
        self.socket.read(Instant::now()).map(drop).map_err(lost)
    }

    /// The next message that came, if there is one.
    pub fn take(&mut self) -> Result<Option<Message>, Fault> {
        match self.waiting.pop_front() {
            Some(message) => Ok(Some(message)),
            None => self.parse(),
        }
    }

    /// Answer a call.
    pub fn answer(&mut self, call: &Message, body: &Out) -> Result<(), Fault> {
        if call.flags & NO_ANSWER != 0 {
            return Ok(());
        }
        let to = call.sender.clone().unwrap_or_default();
        let fields = [(DESTINATION, "s", to.as_str())];
        self.send(RETURN, &fields, Some(call.serial), body, None)
            .map(drop)
    }

    /// Answer a call with an error: its name, and what it says to a person.
    pub fn refuse(&mut self, call: &Message, name: &str, text: &str) -> Result<(), Fault> {
        if call.flags & NO_ANSWER != 0 {
            return Ok(());
        }
        let to = call.sender.clone().unwrap_or_default();
        let fields = [(DESTINATION, "s", to.as_str()), (ERROR_NAME, "s", name)];
        let mut body = Out::default();
        body.string(text);
        self.send(ERROR, &fields, Some(call.serial), &body, None)
            .map(drop)
    }

    /// Tell whoever listens that something happened to the object at `path`.
    pub fn signal(
        &mut self,
        path: &str,
        interface: &str,
        member: &str,
        body: &Out,
    ) -> Result<(), Fault> {
        let fields = [
            (PATH, "o", path),
            (INTERFACE, "s", interface),
            (MEMBER, "s", member),
        ];
        self.send(SIGNAL, &fields, None, body, None).map(drop)
    }

    fn send(
        &mut self,
        kind: u8,
        fields: &[(u8, &str, &str)],
        reply_to: Option<u32>,
        body: &Out,
        file: Option<BorrowedFd<'_>>,
    ) -> Result<u32, Fault> {
        let serial = self.next_serial();
        let flags = if kind == CALL { 0 } else { NO_ANSWER };
        let message = marshal(kind, flags, serial, fields, reply_to, body);
        match file {
            Some(file) => self.socket.write_with(&message, file),
            None => self.socket.write(&message),
        }
        .map_err(lost)?;
        Ok(serial)
    }

    fn next_serial(&mut self) -> u32 {
        // Zero is no serial.
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        self.serial
    }

    /// The first whole message of what has come and isn't taken yet.
    fn parse(&mut self) -> Result<Option<Message>, Fault> {
        let Some(size) = size(self.socket.pending())? else {
            return Ok(None);
        };
        if self.socket.pending().len() < size {
            return Ok(None);
        }
        let bytes = self.socket.take(size);
        Ok(Some(unmarshal(&bytes)))
    }
}

impl AsFd for Bus {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

/// The first of a list of bus addresses that names a socket: none when none
/// does.
fn connect(addresses: &str) -> Option<io::Result<UnixStream>> {
    addresses.split(';').find_map(|address| {
        let keys = address.strip_prefix("unix:")?;
        keys.split(',')
            .find_map(|pair| match pair.split_once('=')? {
                ("path", path) => Some(UnixStream::connect(path)),
                ("abstract", name) => Some(
                    SocketAddr::from_abstract_name(name)
                        .and_then(|address| UnixStream::connect_addr(&address)),
                ),
                _ => None,
            })
    })
}

fn marshal(
    kind: u8,
    flags: u8,
    serial: u32,
    fields: &[(u8, &str, &str)],
    reply_to: Option<u32>,
    body: &Out,
) -> Vec<u8> {
    let mut out = Raw(vec![b'l', kind, flags, 1]);
    out.u32(length(body.raw.0.len())).u32(serial);
    // The fields are an array of (code, value) structures.
    out.array(8, |out| {
        for (code, kind, value) in fields {
            out.field(*code, kind).string(value);
        }
        if let Some(serial) = reply_to {
            out.field(REPLY_SERIAL, "u").u32(serial);
        }
        if !body.signature.is_empty() {
            // A signature's length is one byte, where a string's is four. As a
            // string the bus hangs up on it, saying nothing.
            out.field(SIGNATURE, "g").signature(&body.signature);
        }
        if body.signature.contains('h') {
            out.field(FILES, "u").u32(1);
        }
    });
    out.pad(8);
    out.0.extend_from_slice(&body.raw.0);
    out.0
}

/// A message's whole size, once its fixed part is there.
fn size(bytes: &[u8]) -> Result<Option<usize>, Fault> {
    if bytes.len() < HEADER {
        return Ok(None);
    }
    if bytes[0] != b'l' {
        return Err(Fault::Lost("a message in another byte order".into()));
    }
    let body = word(bytes, 4) as usize;
    let fields = word(bytes, 12) as usize;
    if body > LARGEST || fields > LARGEST {
        return Err(Fault::Lost("a message too large to be one of ours".into()));
    }
    Ok(Some(HEADER + fields.next_multiple_of(8) + body))
}

/// A whole message, of the size [`size`] gave.
fn unmarshal(bytes: &[u8]) -> Message {
    let fields = word(bytes, 12) as usize;
    let mut message = Message {
        kind: bytes[1],
        flags: bytes[2],
        serial: word(bytes, 8),
        body: bytes[HEADER + fields.next_multiple_of(8)..].to_vec(),
        ..Message::default()
    };
    // From the message's start, which its alignment counts from.
    let mut reader = In {
        bytes: &bytes[..HEADER + fields],
        at: HEADER,
    };
    while let Some((code, kind)) = reader.field() {
        match kind {
            "u" => {
                let value = reader.u32();
                if code == REPLY_SERIAL {
                    message.reply_to = value;
                }
            }
            "s" | "o" => {
                let value = reader.string().map(str::to_string);
                match code {
                    PATH => message.path = value,
                    INTERFACE => message.interface = value,
                    MEMBER => message.member = value,
                    ERROR_NAME => message.error = value,
                    SENDER => message.sender = value,
                    _ => {}
                }
            }
            "g" => {
                let value = reader.kind().unwrap_or_default();
                if code == SIGNATURE {
                    message.signature = value.to_string();
                }
            }
            // Its length unknown, so is where the next one starts.
            _ => break,
        }
    }
    message
}

fn word(bytes: &[u8], at: usize) -> u32 {
    let word = bytes[at..at + 4].try_into().unwrap_or_default();
    u32::from_le_bytes(word)
}

fn length(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// A value that says its own kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    U32(u32),
    I32(i32),
    Bool(bool),
    F64(f64),
    Text(&'a str),
    /// An object's path.
    Path(&'a str),
}

/// A body being written, with the signature that goes with it: the bus hangs
/// up on one that says something else than the body holds.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Out {
    raw: Raw,
    signature: String,
}

impl Out {
    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.signature.push('u');
        self.raw.u32(value);
        self
    }

    pub fn i32(&mut self, value: i32) -> &mut Self {
        self.signature.push('i');
        self.raw.u32(value.cast_unsigned());
        self
    }

    pub fn i64(&mut self, value: i64) -> &mut Self {
        self.signature.push('x');
        self.raw.pad(8);
        self.raw.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn f64(&mut self, value: f64) -> &mut Self {
        self.signature.push('d');
        self.raw.f64(value);
        self
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.signature.push('b');
        self.raw.u32(value.into());
        self
    }

    /// The file that goes with the call, of which there is one.
    pub fn file(&mut self) -> &mut Self {
        self.signature.push('h');
        self.raw.u32(0);
        self
    }

    pub fn string(&mut self, text: &str) -> &mut Self {
        self.signature.push('s');
        self.raw.string(text);
        self
    }

    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.signature.push_str("ay");
        self.raw.u32(length(bytes.len()));
        self.raw.0.extend_from_slice(bytes);
        self
    }

    /// A value with its kind.
    pub fn value(&mut self, value: Value<'_>) -> &mut Self {
        self.signature.push('v');
        match value {
            Value::U32(value) => self.raw.signature("u").u32(value),
            Value::I32(value) => self.raw.signature("i").u32(value.cast_unsigned()),
            Value::Bool(value) => self.raw.signature("b").u32(value.into()),
            Value::F64(value) => self.raw.signature("d").f64(value),
            Value::Text(text) => self.raw.signature("s").string(text),
            Value::Path(path) => self.raw.signature("o").string(path),
        };
        self
    }

    /// The same for what is made of more than one: `write` writes what
    /// `signature` says.
    pub fn variant(&mut self, signature: &str, write: impl FnOnce(&mut Self)) -> &mut Self {
        self.raw.signature(signature);
        let written = self.within(write);
        debug_assert_eq!(written, signature);
        self.signature.push('v');
        self
    }

    /// Any number of values, each of the kind `of`.
    pub fn array(&mut self, of: &str, write: impl FnOnce(&mut Self)) -> &mut Self {
        let open = self.raw.open(alignment(of));
        let written = self.within(write);
        self.raw.close(open);
        debug_assert_eq!(written, of.repeat(written.len() / of.len()));
        self.signature.push('a');
        self.signature.push_str(of);
        self
    }

    pub fn structure(&mut self, write: impl FnOnce(&mut Self)) -> &mut Self {
        self.raw.pad(8);
        let written = self.within(write);
        self.signature.push_str(&format!("({written})"));
        self
    }

    /// An entry of a dictionary, which is an array of them: its key, then its
    /// value.
    pub fn entry(&mut self, write: impl FnOnce(&mut Self)) -> &mut Self {
        self.raw.pad(8);
        let written = self.within(write);
        self.signature.push_str(&format!("{{{written}}}"));
        self
    }

    /// Write something inside another: the signature of that alone.
    fn within(&mut self, write: impl FnOnce(&mut Self)) -> String {
        let outer = std::mem::take(&mut self.signature);
        write(self);
        std::mem::replace(&mut self.signature, outer)
    }
}

/// Bytes being written. Their alignment counts from their start; a body's
/// comes at a multiple of 8 in its message.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Raw(Vec<u8>);

impl Raw {
    fn pad(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    fn u32(&mut self, value: u32) -> &mut Self {
        self.pad(4);
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    fn f64(&mut self, value: f64) -> &mut Self {
        self.pad(8);
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// A string, or an object's path.
    fn string(&mut self, text: &str) -> &mut Self {
        self.u32(length(text.len()));
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
        self
    }

    fn signature(&mut self, text: &str) -> &mut Self {
        self.0.push(u8::try_from(text.len()).unwrap_or(u8::MAX));
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
        self
    }

    /// A header field's code and the kind of the value to come.
    fn field(&mut self, code: u8, kind: &str) -> &mut Self {
        self.pad(8);
        self.0.push(code);
        self.signature(kind)
    }

    /// An array whose elements are aligned to `element`.
    fn array(&mut self, element: usize, write: impl FnOnce(&mut Self)) {
        let open = self.open(element);
        write(self);
        self.close(open);
    }

    /// Begin an array: where its length goes, and where its elements start.
    fn open(&mut self, element: usize) -> (usize, usize) {
        self.u32(0);
        let at = self.0.len() - 4;
        // Its length leaves out what pads its first element.
        self.pad(element);
        (at, self.0.len())
    }

    fn close(&mut self, (at, start): (usize, usize)) {
        let len = length(self.0.len() - start).to_le_bytes();
        self.0[at..at + 4].copy_from_slice(&len);
    }
}

/// What a value of the first kind in `signature` is aligned to.
fn alignment(signature: &str) -> usize {
    match signature.as_bytes().first() {
        Some(b'(' | b'{' | b'd' | b't' | b'x') => 8,
        Some(b'v' | b'y' | b'g') => 1,
        Some(b'n' | b'q') => 2,
        _ => 4,
    }
}

/// The kinds after the first whole one in `signature`.
fn after(signature: &str) -> Option<&str> {
    let mut depth = 0;
    for (at, kind) in signature.bytes().enumerate() {
        match kind {
            // Of what follows.
            b'a' => continue,
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return signature.get(at + 1..);
        }
    }
    None
}

/// A body being read: each answers none where the body holds no such thing
/// there.
#[derive(Debug)]
pub struct In<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> In<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub fn u32(&mut self) -> Option<u32> {
        let at = self.at.next_multiple_of(4);
        let bytes = self.bytes.get(at..at + 4)?;
        self.at = at + 4;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(u32::cast_signed)
    }

    pub fn bool(&mut self) -> Option<bool> {
        self.u32().map(|value| value != 0)
    }

    pub fn f64(&mut self) -> Option<f64> {
        let at = self.at.next_multiple_of(8);
        let bytes = self.bytes.get(at..at + 8)?;
        self.at = at + 8;
        Some(f64::from_le_bytes(bytes.try_into().ok()?))
    }

    pub fn string(&mut self) -> Option<&'a str> {
        let len = self.u32()? as usize;
        self.text(len)
    }

    /// An array of values of the kind `of`, each read by `read`.
    pub fn array<T>(
        &mut self,
        of: &str,
        mut read: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let end = self.open(of)?;
        let mut values = Vec::new();
        while self.at < end {
            values.push(read(self)?);
        }
        Some(values)
    }

    /// An array of numbers.
    pub fn i32s(&mut self) -> Option<Vec<i32>> {
        self.array("i", Self::i32)
    }

    /// The start of a structure, whose members follow.
    pub fn structure(&mut self) -> &mut Self {
        self.at = self.at.next_multiple_of(8);
        self
    }

    /// Begin an array: where it ends.
    fn open(&mut self, of: &str) -> Option<usize> {
        let len = self.u32()? as usize;
        self.at = self.at.next_multiple_of(alignment(of));
        let end = self.at.checked_add(len)?;
        (end <= self.bytes.len()).then_some(end)
    }

    /// A value that says its own kind: none where it's of another than
    /// [`Value`] has.
    pub fn value(&mut self) -> Option<Value<'a>> {
        let kind = self.kind()?;
        self.value_of(kind)
    }

    fn value_of(&mut self, kind: &str) -> Option<Value<'a>> {
        Some(match kind {
            "u" => Value::U32(self.u32()?),
            "i" => Value::I32(self.i32()?),
            "b" => Value::Bool(self.bool()?),
            "s" => Value::Text(self.string()?),
            "o" => Value::Path(self.string()?),
            "d" => Value::F64(self.f64()?),
            _ => return None,
        })
    }

    /// A dictionary from words to values, without those of a kind that
    /// [`Value`] hasn't. Where the body holds none, there is nothing in it.
    pub fn dictionary(&mut self) -> Vec<(&'a str, Value<'a>)> {
        let mut entries = Vec::new();
        let Some(end) = self.open("{") else {
            return entries;
        };
        while self.at < end {
            let (Some(key), Some(kind)) = (self.structure().string(), self.kind()) else {
                break;
            };
            match self.value_of(kind) {
                Some(value) => entries.push((key, value)),
                None if self.skip(kind, 0).is_some() => {}
                None => break,
            }
        }
        // What follows it is there, whatever was in it.
        self.at = end;
        entries
    }

    /// Pass over a value of this kind.
    pub fn pass_over(&mut self, kind: &str) -> Option<()> {
        self.skip(kind, 0).map(drop)
    }

    /// Pass over a value of the first kind in `signature`: the kinds after it.
    fn skip<'s>(&mut self, signature: &'s str, depth: u32) -> Option<&'s str> {
        // The bus takes no deeper ones either.
        if depth > 64 {
            return None;
        }
        let (kind, rest) = signature.split_at_checked(1)?;
        match kind {
            "y" => self.pass(1, 1)?,
            "n" | "q" => self.pass(2, 2)?,
            "b" | "i" | "u" | "h" => self.pass(4, 4)?,
            "x" | "t" | "d" => self.pass(8, 8)?,
            "s" | "o" => drop(self.string()?),
            "g" => drop(self.kind()?),
            "v" => {
                let within = self.kind()?;
                self.skip(within, depth + 1)?;
            }
            "a" => {
                self.at = self.open(rest)?;
                return after(rest);
            }
            "(" | "{" => {
                self.structure();
                let mut left = rest;
                while !left.starts_with([')', '}']) {
                    left = self.skip(left, depth + 1)?;
                }
                return left.get(1..);
            }
            _ => return None,
        }
        Some(rest)
    }

    /// Pass over `size` bytes, aligned to `to`.
    fn pass(&mut self, size: usize, to: usize) -> Option<()> {
        let end = self.at.next_multiple_of(to).checked_add(size)?;
        self.at = (end <= self.bytes.len()).then_some(end)?;
        Some(())
    }

    /// The kind of a value that says it itself, which comes next.
    pub fn kind(&mut self) -> Option<&'a str> {
        let len = *self.bytes.get(self.at)?;
        self.at += 1;
        self.text(len.into())
    }

    fn text(&mut self, len: usize) -> Option<&'a str> {
        let end = self.at.checked_add(len)?;
        let text = self.bytes.get(self.at..end)?;
        // And the zero that ends it.
        self.at = end + 1;
        std::str::from_utf8(text).ok()
    }

    /// A header field's code and its value's kind.
    fn field(&mut self) -> Option<(u8, &'a str)> {
        self.at = self.at.next_multiple_of(8);
        let code = *self.bytes.get(self.at)?;
        self.at += 1;
        Some((code, self.kind()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What systemd's `busctl` sent for `call org.freedesktop.DBus
    /// /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s org.kde.KWin`.
    const CALL_BYTES: &[u8] = b"l\x01\x04\x01\x11\x00\x00\x00\x02\x00\x00\x00\x7f\x00\x00\x00\
        \x01\x01o\x00\x15\x00\x00\x00/org/freedesktop/DBus\x00\x00\x00\
        \x03\x01s\x00\x0c\x00\x00\x00NameHasOwner\x00\x00\x00\x00\
        \x02\x01s\x00\x14\x00\x00\x00org.freedesktop.DBus\x00\x00\x00\x00\
        \x06\x01s\x00\x14\x00\x00\x00org.freedesktop.DBus\x00\x00\x00\x00\
        \x08\x01g\x00\x01s\x00\x00\
        \x0c\x00\x00\x00org.kde.KWin\x00";

    #[test]
    fn writes_a_call_as_the_bus_reads_it() {
        let mut body = Out::default();
        body.string("org.kde.KWin");
        // In busctl's order, and with its flag for a password prompt.
        let fields = [
            (PATH, "o", DAEMON.path),
            (MEMBER, "s", "NameHasOwner"),
            (INTERFACE, "s", DAEMON.interface),
            (DESTINATION, "s", DAEMON.name),
        ];
        let bytes = marshal(CALL, 4, 2, &fields, None, &body);
        assert_eq!(bytes, CALL_BYTES);
    }

    #[test]
    fn reads_what_it_writes() {
        assert_eq!(size(CALL_BYTES), Ok(Some(CALL_BYTES.len())));
        assert_eq!(size(&CALL_BYTES[..HEADER - 1]), Ok(None), "not all there");
        let call = unmarshal(CALL_BYTES);
        assert!(call.is_call());
        assert!(call.is(DAEMON.interface, "NameHasOwner"));
        assert!(!call.is("org.other", "NameHasOwner"));
        assert_eq!(call.path.as_deref(), Some(DAEMON.path));
        assert_eq!(call.signature, "s");
        assert_eq!(In::new(&call.body).string(), Some("org.kde.KWin"));

        // An error's name and the call it answers, past fields of every kind.
        let mut body = Out::default();
        body.string("No such name");
        let fields = [
            (DESTINATION, "s", ":1.5"),
            (ERROR_NAME, "s", UNKNOWN_SERVICE),
        ];
        let error = unmarshal(&marshal(ERROR, 1, 9, &fields, Some(7), &body));
        assert_eq!(error.reply_to, Some(7));
        assert_eq!(error.error.as_deref(), Some(UNKNOWN_SERVICE));
        assert!(!error.is_call());
    }

    #[test]
    fn aligns_numbers_after_strings() {
        let mut body = Out::default();
        body.string("ab").u32(7).string("").u32(9);
        assert_eq!(body.signature, "susu");
        let mut read = In::new(&body.raw.0);
        assert_eq!(read.string(), Some("ab"));
        assert_eq!(read.u32(), Some(7));
        assert_eq!(read.string(), Some(""));
        assert_eq!(read.u32(), Some(9));
        assert_eq!(read.u32(), None, "nothing left");
        // A length past the end is no string.
        assert_eq!(In::new(&[200, 0, 0, 0, b'x']).string(), None);
    }

    #[test]
    fn writes_values_within_values_and_reads_them() {
        let mut body = Out::default();
        body.u32(1).array("{sv}", |out| {
            out.entry(|out| {
                out.string("width").value(Value::U32(1920));
            });
            out.entry(|out| {
                out.string("scale").value(Value::F64(1.5));
            });
            out.entry(|out| {
                out.string("name").value(Value::Text("DP-1"));
            });
            out.entry(|out| {
                out.string("list").variant("ai", |out| {
                    out.array("i", |out| {
                        out.i32(-7).i32(8);
                    });
                });
            });
        });
        assert_eq!(body.signature, "ua{sv}");
        let mut read = In::new(&body.raw.0);
        assert_eq!(read.u32(), Some(1));
        let expected = [
            ("width", Value::U32(1920)),
            ("scale", Value::F64(1.5)),
            ("name", Value::Text("DP-1")),
        ];
        assert_eq!(read.dictionary(), expected, "without what it can't read");

        let mut body = Out::default();
        body.structure(|out| {
            out.i32(-1).bytes(b"abc").bool(true);
        })
        .array("i", |out| {
            out.i32(5).i32(-6);
        })
        .array("(ii)", |_| {})
        .value(Value::Path("/a"));
        assert_eq!(body.signature, "(iayb)aia(ii)v");
        let mut read = In::new(&body.raw.0);
        assert_eq!((read.i32(), read.u32()), (Some(-1), Some(3)));
        read.at += 3;
        assert_eq!(read.u32(), Some(1), "after what pads it");
        assert_eq!(read.i32s(), Some(vec![5, -6]));
        assert_eq!(read.u32(), Some(0));
        read.at = read.at.next_multiple_of(8);
        assert_eq!(read.value(), Some(Value::Path("/a")));
    }

    /// As a compositor's state is: structures in arrays in structures, and
    /// values of many kinds in dictionaries, which are read past.
    #[test]
    fn reads_on_after_what_it_does_not_know() {
        let mut body = Out::default();
        body.array("(sada{sv})", |out| {
            for (name, scales) in [("a", &[1.0, 1.25][..]), ("bcd", &[])] {
                out.structure(|out| {
                    out.string(name);
                    out.array("d", |out| {
                        for scale in scales {
                            out.f64(*scale);
                        }
                    });
                    out.array("{sv}", |out| {
                        out.entry(|out| {
                            out.string("odd").variant("(ya{s(nv)}g)", |out| {
                                out.structure(|out| {
                                    out.raw.0.push(7);
                                    out.signature.push('y');
                                    out.array("{s(nv)}", |out| {
                                        out.entry(|out| {
                                            out.string("x").structure(|out| {
                                                out.raw.pad(2);
                                                out.raw.0.extend([1, 0]);
                                                out.signature.push('n');
                                                out.value(Value::F64(2.0));
                                            });
                                        });
                                    });
                                    out.raw.signature("as");
                                    out.signature.push('g');
                                });
                            });
                        });
                        out.entry(|out| {
                            out.string("known").value(Value::Bool(true));
                        });
                    });
                });
            }
        });
        body.u32(9);
        let mut read = In::new(&body.raw.0);
        let list = read.array("(", |read| {
            let name = read.structure().string()?;
            let scales = read.array("d", In::f64)?;
            Some((name, scales, read.dictionary()))
        });
        let known = vec![("known", Value::Bool(true))];
        let expected = [
            ("a", vec![1.0, 1.25], known.clone()),
            ("bcd", vec![], known),
        ];
        assert_eq!(list.as_deref(), Some(&expected[..]));
        assert_eq!(read.u32(), Some(9), "what comes after them");
        let mut read = In::new(&body.raw.0);
        read.pass_over("a(sada{sv})").unwrap();
        assert_eq!(read.u32(), Some(9), "the same without a look");
        // Cut short, there is no such list.
        let mut cut = In::new(&body.raw.0[..40]);
        assert_eq!(cut.array("(", |read| read.structure().string()), None);
        assert_eq!(after("a{s(nv)}gu"), Some("gu"));
        assert_eq!(after("(a"), None);
    }

    #[test]
    fn refuses_what_no_bus_of_ours_sends() {
        let mut other = CALL_BYTES.to_vec();
        other[0] = b'B';
        assert!(size(&other).is_err(), "another byte order");
        other[0] = b'l';
        other[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(size(&other).is_err(), "too large");
    }

    #[test]
    fn talks_to_another_end_without_a_bus() {
        let (mut near, mut far) = Bus::pair().unwrap();
        let answering = std::thread::spawn(move || {
            crate::wait([far.as_fd()], None).unwrap();
            far.read().unwrap();
            let call = far.take().unwrap().unwrap();
            assert!(call.is("test.Echo", "Go"));
            far.signal("/a", "test.Echo", "Gone", &Out::default())
                .unwrap();
            far.answer(&call, Out::default().f64(0.5)).unwrap();
        });
        let peer = Peer {
            name: "test.Echo",
            path: "/a",
            interface: "test.Echo",
        };
        let body = near.call(peer, "Go", &Out::default(), Duration::from_secs(5));
        assert_eq!(In::new(&body.unwrap()).f64(), Some(0.5));
        let signal = near.take().unwrap().unwrap();
        assert!(signal.is("test.Echo", "Gone") && !signal.is_call());
        answering.join().unwrap();
        assert!(near.read().is_err(), "the other end is gone");
    }

    /// They are all there before the first is answered, and an answer finds
    /// its call.
    #[test]
    fn makes_calls_at_once() {
        const CALLS: [&str; 3] = ["One", "Two", "Three"];
        let (mut near, mut far) = Bus::pair().unwrap();
        let answering = std::thread::spawn(move || {
            crate::wait([far.as_fd()], None).unwrap();
            far.read().unwrap();
            let calls = CALLS.map(|name| {
                let call = far.take().unwrap().unwrap();
                assert!(call.is("test.Echo", name));
                call
            });
            far.signal("/a", "test.Echo", "Heard", &Out::default())
                .unwrap();
            // In another order than they were asked in.
            for (at, call) in calls.iter().enumerate().rev() {
                match at {
                    1 => far.refuse(call, "test.No", "not that").unwrap(),
                    at => far.answer(call, Out::default().f64(at as f64)).unwrap(),
                }
            }
        });
        let peer = Peer {
            name: "test.Echo",
            path: "/a",
            interface: "test.Echo",
        };
        let answers = near.call_at_once(&CALLS.map(|name| (peer, name)), Duration::from_secs(5));
        let answers = answers.unwrap();
        assert_eq!(answers.len(), 3);
        for at in [0, 2] {
            let body = answers[at].as_ref().unwrap();
            assert_eq!(In::new(body).f64(), Some(at as f64));
        }
        assert!(matches!(&answers[1], Err(Fault::Refused { name, .. }) if name == "test.No"));
        assert!(near.take().unwrap().unwrap().is("test.Echo", "Heard"));
        assert_eq!(near.take().unwrap(), None, "nothing is left over");
        answering.join().unwrap();
        let gone = near.call_at_once(&[(peer, "One")], Duration::from_secs(5));
        assert!(matches!(gone, Err(Fault::Lost(_))));
    }

    #[test]
    fn finds_the_socket_an_address_names() {
        assert!(connect("tcp:host=localhost,port=1").is_none());
        let missing = connect("tcp:host=x;unix:path=/nowhere/bus,guid=ab");
        assert!(missing.is_some_and(|answer| answer.is_err()));
    }

    /// Needs a session bus: `dbus-run-session -- cargo test -p vdd-session --
    /// --ignored`.
    #[test]
    #[ignore = "needs a session bus"]
    fn calls_and_answers_on_a_real_bus() {
        const NAME: &str = "io.github.nomi_san.ParsecDisplay.Test";
        let peer = Peer {
            name: NAME,
            path: "/test",
            interface: "test.Echo",
        };
        let within = Duration::from_secs(5);
        let mut client = Bus::open().unwrap();
        assert!(!client.owned(NAME).unwrap());
        let refused = client.call(peer, "Twice", &Out::default(), within);
        assert!(
            matches!(&refused, Err(Fault::Refused { name, .. }) if name == UNKNOWN_SERVICE),
            "{refused:?}"
        );

        let (ready, on) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut bus = Bus::open().unwrap();
            assert!(bus.own(NAME).unwrap());
            assert!(!Bus::open().unwrap().own(NAME).unwrap(), "taken");
            ready.send(()).unwrap();
            let mut answered = 0;
            while answered < 2 {
                crate::wait([bus.as_fd()], None).unwrap();
                bus.read().unwrap();
                while let Some(message) = bus.take().unwrap() {
                    if message.is(peer.interface, "Twice") {
                        let number = In::new(&message.body).u32().unwrap();
                        let mut body = Out::default();
                        body.u32(2 * number);
                        bus.answer(&message, &body).unwrap();
                        answered += 1;
                    } else if message.is_call() {
                        bus.refuse(&message, UNKNOWN_METHOD, "only Twice").unwrap();
                        answered += 1;
                    }
                }
            }
            bus.give_up(NAME).unwrap();
        });
        on.recv().unwrap();
        let mut body = Out::default();
        body.u32(21);
        let answer = client.call(peer, "Twice", &body, within).unwrap();
        assert_eq!(In::new(&answer).u32(), Some(42));
        assert_eq!(
            client.call(peer, "Thrice", &Out::default(), within),
            Err(Fault::Refused {
                name: UNKNOWN_METHOD.into(),
                text: "only Twice".into()
            })
        );
        server.join().unwrap();
        assert!(!client.owned(NAME).unwrap(), "given up");
    }
}
