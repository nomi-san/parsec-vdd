//! A socket read in pieces. What has come and isn't taken yet stays, so a
//! message that a time-out cuts in two is whole once its rest comes.

use std::io::{self, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

/// How long the other end may take nothing before a write gives up.
const WRITE_WITHIN: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Socket {
    stream: UnixStream,
    pending: Vec<u8>,
}

impl Socket {
    pub fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_write_timeout(Some(WRITE_WITHIN))?;
        Ok(Self {
            stream,
            pending: Vec::new(),
        })
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    /// The same, and give the other end `file`, which it gets as one of its
    /// own.
    pub fn write_with(&mut self, bytes: &[u8], file: BorrowedFd<'_>) -> io::Result<()> {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = SendAncillaryBuffer::new(&mut space);
        let files = [file];
        beside.push(SendAncillaryMessage::ScmRights(&files));
        let bytes_first = [IoSlice::new(bytes)];
        // It goes with the first of the bytes.
        let sent = sendmsg(&self.stream, &bytes_first, &mut beside, SendFlags::empty())?;
        self.stream.write_all(&bytes[sent..])
    }

    /// Wait until `deadline` for more to come: false when nothing did, an
    /// error when the other end is gone.
    pub fn read(&mut self, deadline: Instant) -> io::Result<bool> {
        // A time-out of zero would mean none at all.
        let left = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        self.stream.set_read_timeout(Some(left))?;
        let mut chunk = [0; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => {
                    self.pending.extend_from_slice(&chunk[..read]);
                    return Ok(true);
                }
                Err(error) => match error.kind() {
                    io::ErrorKind::Interrupted => {}
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => return Ok(false),
                    _ => return Err(error),
                },
            }
        }
    }

    /// What has come and isn't taken yet.
    pub fn pending(&self) -> &[u8] {
        &self.pending
    }

    /// Take the first `len` bytes of [`Self::pending`].
    pub fn take(&mut self, len: usize) -> Vec<u8> {
        self.pending.drain(..len).collect()
    }
}

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// Wait until one of `sockets` has something to read or its other end is
/// gone, at most `within`, or for as long as it takes. Answers for each.
pub fn wait<const N: usize>(
    sockets: [BorrowedFd<'_>; N],
    within: Option<Duration>,
) -> io::Result<[bool; N]> {
    let mut fds = sockets.map(|socket| PollFd::from_borrowed_fd(socket, PollFlags::IN));
    let within = within.map(|within| Timespec {
        tv_sec: within.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: within.subsec_nanos().into(),
    });
    match poll(&mut fds, within.as_ref()) {
        Ok(_) | Err(Errno::INTR) => Ok(fds.map(|fd| !fd.revents().is_empty())),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(20)
    }

    #[test]
    fn keeps_what_came_before_a_time_out() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let mut socket = Socket::new(near).unwrap();
        far.write_all(b"hal").unwrap();
        assert!(socket.read(soon()).unwrap());
        assert!(!socket.read(soon()).unwrap(), "nothing more yet");
        far.write_all(b"ves").unwrap();
        assert!(socket.read(soon()).unwrap());
        assert_eq!(socket.pending(), b"halves");
        assert_eq!(socket.take(4), b"halv");
        assert_eq!(socket.pending(), b"es");
        drop(far);
        assert!(socket.read(soon()).is_err(), "the other end is gone");
    }

    #[test]
    fn says_which_socket_has_something() {
        let (a, _keep) = UnixStream::pair().unwrap();
        let (b, mut far) = UnixStream::pair().unwrap();
        let within = Some(Duration::from_millis(20));
        let fds = || [a.as_fd(), b.as_fd()];
        assert_eq!(wait(fds(), within).unwrap(), [false, false]);
        far.write_all(b"x").unwrap();
        assert_eq!(wait(fds(), None).unwrap(), [false, true]);
        drop(far);
        assert_eq!(wait(fds(), None).unwrap(), [false, true], "gone counts too");
    }
}
