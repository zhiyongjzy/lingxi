//! Length-prefixed, versioned private IPC. Nonblocking, bounded, and scrubbed.
use crate::{VERSION, secret::erase};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    marker::PhantomData,
    os::{
        fd::{AsRawFd, RawFd},
        unix::net::UnixStream,
    },
};

pub const MAX_FRAME: usize = 32 * 1024;
const MAX_QUEUE: usize = 4 * MAX_FRAME;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    version: u32,
    message: T,
}
struct Frame {
    bytes: Vec<u8>,
    written: usize,
}
impl Write for Frame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() > MAX_FRAME + 4 {
            return Err(invalid("Private message exceeds limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        erase(&mut self.bytes);
    }
}
pub struct Channel<Tx, Rx> {
    stream: UnixStream,
    input: Vec<u8>,
    queue: VecDeque<Frame>,
    queued: usize,
    marker: PhantomData<(Tx, Rx)>,
}
impl<Tx: Serialize, Rx: DeserializeOwned> Channel<Tx, Rx> {
    pub fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            input: Vec::with_capacity(MAX_FRAME + 4),
            queue: VecDeque::new(),
            queued: 0,
            marker: PhantomData,
        })
    }
    pub fn fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }
    pub fn pending(&self) -> bool {
        !self.queue.is_empty()
    }
    pub fn send(&mut self, message: Tx) -> io::Result<()> {
        let mut frame = Frame {
            bytes: Vec::with_capacity(MAX_FRAME + 4),
            written: 0,
        };
        frame.bytes.extend_from_slice(&[0; 4]);
        serde_json::to_writer(
            &mut frame,
            &Envelope {
                version: VERSION,
                message,
            },
        )
        .map_err(|_| invalid("Cannot encode private message"))?;
        if self.queued + frame.bytes.len() > MAX_QUEUE {
            return Err(invalid("Private message exceeds limit"));
        }
        let length = (frame.bytes.len() - 4) as u32;
        frame.bytes[..4].copy_from_slice(&length.to_be_bytes());
        self.queued += frame.bytes.len();
        self.queue.push_back(frame);
        self.flush()
    }
    pub fn flush(&mut self) -> io::Result<()> {
        while let Some(frame) = self.queue.front_mut() {
            match self.stream.write(&frame.bytes[frame.written..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Private peer closed",
                    ));
                }
                Ok(n) => {
                    erase(&mut frame.bytes[frame.written..frame.written + n]);
                    frame.written += n;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            if frame.written == frame.bytes.len() {
                self.queued -= frame.bytes.len();
                self.queue.pop_front();
            }
        }
        Ok(())
    }
    /// Closed streams are errors, including closure halfway through a message.
    pub fn receive(&mut self) -> io::Result<Vec<Rx>> {
        self.flush()?;
        let mut messages = Vec::new();
        loop {
            if self.input.len() >= 4 {
                let length = u32::from_be_bytes(self.input[..4].try_into().unwrap()) as usize;
                if length == 0 || length > MAX_FRAME {
                    return Err(invalid("Invalid private frame length"));
                }
                if self.input.len() == length + 4 {
                    let result = serde_json::from_slice::<Envelope<Rx>>(&self.input[4..]);
                    erase(&mut self.input);
                    self.input.clear();
                    let packet = result.map_err(|_| invalid("Invalid private message"))?;
                    if packet.version != VERSION {
                        return Err(invalid("Unsupported private protocol version"));
                    }
                    messages.push(packet.message);
                    if messages.len() == 16 {
                        return Ok(messages);
                    }
                }
            }
            let needed = if self.input.len() < 4 {
                4 - self.input.len()
            } else {
                u32::from_be_bytes(self.input[..4].try_into().unwrap()) as usize + 4
                    - self.input.len()
            };
            let mut scratch = [0u8; 4096];
            match self.stream.read(&mut scratch[..needed.min(4096)]) {
                Ok(0) if !messages.is_empty() => return Ok(messages),
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Private peer closed",
                    ));
                }
                Ok(n) => self.input.extend_from_slice(&scratch[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(messages),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e),
            }
            erase(&mut scratch);
        }
    }
    pub fn wait(&mut self, timeout_ms: i32) -> io::Result<Vec<Rx>> {
        let mut fd = libc::pollfd {
            fd: self.fd(),
            events: libc::POLLIN | if self.pending() { libc::POLLOUT } else { 0 },
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut fd, 1, timeout_ms) };
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
        self.receive()
    }
}
impl<Tx, Rx> Drop for Channel<Tx, Rx> {
    fn drop(&mut self) {
        erase(&mut self.input);
    }
}
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Secret, UiEvent, UiRequest};
    #[test]
    fn credential_roundtrip_and_partial_frames_are_handled() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut tx = Channel::<UiRequest, UiEvent>::new(a).unwrap();
        let mut rx = Channel::<UiEvent, UiRequest>::new(b).unwrap();
        tx.send(UiRequest::Begin {
            generation: 3,
            answer: Secret::from_text("a\\\"密码").unwrap(),
        })
        .unwrap();
        let received = rx.receive().unwrap();
        assert!(
            matches!(&received[0], UiRequest::Begin { generation:3, answer } if answer.text() == "a\\\"密码")
        );
        let (mut a, b) = UnixStream::pair().unwrap();
        let mut rx = Channel::<UiEvent, UiRequest>::new(b).unwrap();
        a.write_all(&[0, 0]).unwrap();
        assert!(rx.receive().unwrap().is_empty());
        a.write_all(&[255, 255]).unwrap();
        assert!(rx.receive().is_err());
    }
    #[test]
    fn versions_and_unknown_fields_are_rejected_without_echoing_data() {
        for packet in [
            r#"{"version":2,"message":{"type":"Hello"}}"#,
            r#"{"version":1,"message":{"type":"Hello","secret":"never-log-me"}}"#,
        ] {
            let (mut a, b) = UnixStream::pair().unwrap();
            let mut rx = Channel::<UiEvent, UiRequest>::new(b).unwrap();
            a.write_all(&(packet.len() as u32).to_be_bytes()).unwrap();
            a.write_all(packet.as_bytes()).unwrap();
            let e = rx.receive().unwrap_err();
            assert!(!e.to_string().contains("never-log-me"));
        }
    }
}
