use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::Error;
use crate::cipher;
use crate::frame::{self, ANSWER_SESSION, Codec, FINISH_SESSION, Message, START_SESSION, Version};
use crate::key::{self, Key};
use crate::request::Request;

const PATIENCE_TO_RESOLVE: Duration = Duration::from_secs(3);
const PATIENCE_TO_CONNECT: Duration = Duration::from_secs(3);
const PATIENCE_TO_SEND: Duration = Duration::from_secs(3);
const SHORTEST_WAIT: Duration = Duration::from_millis(1);
const SIGNATURE: usize = 32;

pub(crate) struct Link {
    stream: TcpStream,
    codec: Codec,
    buffer: Vec<u8>,
}

pub(crate) struct Writer {
    stream: TcpStream,
    codec: Codec,
}

impl Link {
    pub fn open(address: &str) -> Result<TcpStream, Error> {
        let unreachable = |error: std::io::Error| Error::Unreachable(error.kind().to_string());
        let name = address.to_owned();
        let target = within(PATIENCE_TO_RESOLVE, move || resolve(&name))?;
        let stream = TcpStream::connect_timeout(&target, PATIENCE_TO_CONNECT).map_err(unreachable)?;
        stream.set_nodelay(true).map_err(unreachable)?;
        stream.set_write_timeout(Some(PATIENCE_TO_SEND)).map_err(unreachable)?;
        Ok(stream)
    }

    pub fn start(stream: TcpStream, version: Version, key: Key, until: Instant) -> Result<Link, Error> {
        let mut link = Link { stream, codec: Codec::new(version, key), buffer: Vec::new() };
        if version.has_sessions() {
            link.agree_on_a_session(key, until)?;
        }
        Ok(link)
    }

    pub fn writer(&self) -> Result<Writer, Error> {
        let stream = self.stream.try_clone().map_err(|_| Error::Closed)?;
        Ok(Writer { stream, codec: self.codec.clone() })
    }

    pub fn next(&mut self, until: Instant) -> Result<Option<Message>, Error> {
        loop {
            if let Some(length) = frame::length(&self.buffer)?
                && self.buffer.len() >= length
            {
                let message = self.codec.read(&self.buffer[..length]);
                self.buffer.drain(..length);
                return message.map(Some);
            }
            let Some(wait) = until.checked_duration_since(Instant::now()) else { return Ok(None) };
            self.stream.set_read_timeout(Some(wait.max(SHORTEST_WAIT))).map_err(|_| Error::Closed)?;
            let mut chunk = [0; 2048];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(Error::Closed),
                Ok(length) => self.buffer.extend(&chunk[..length]),
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(_) => return Err(Error::Closed),
            }
        }
    }

    fn agree_on_a_session(&mut self, key: Key, until: Instant) -> Result<(), Error> {
        let ours: [u8; key::LENGTH] = cipher::random();
        self.send(START_SESSION, &ours)?;
        let answer = self.next(until)?.ok_or(Error::NotAccepted)?;
        if answer.command != ANSWER_SESSION {
            return Err(Error::NotAccepted);
        }
        let (theirs, rest) = answer.text.split_first_chunk::<{ key::LENGTH }>().ok_or(Error::Unreadable)?;
        let signature = rest.get(..SIGNATURE).ok_or(Error::Unreadable)?;
        if !cipher::is_signed(&ours, signature, &key) {
            return Err(Error::KeyWrong);
        }
        self.send(FINISH_SESSION, &cipher::sign(theirs, &key))?;
        self.codec.change_key(session_key(self.codec.version(), &ours, theirs, &key));
        Ok(())
    }

    fn send(&mut self, command: u32, text: &[u8]) -> Result<(), Error> {
        let (_, frame) = self.codec.write(command, text);
        self.stream.write_all(&frame).map_err(|_| Error::Closed)
    }
}

impl Writer {
    pub fn version(&self) -> Version {
        self.codec.version()
    }

    pub fn send(&mut self, request: &Request) -> Result<u32, Error> {
        let (sequence, frame) = self.codec.write(request.command, &request.text);
        if let Err(error) = self.stream.write_all(&frame) {
            let _ = self.stream.shutdown(Shutdown::Both);
            let took_too_long = matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut);
            return Err(if took_too_long { Error::Silent } else { Error::Closed });
        }
        Ok(sequence)
    }
}

fn resolve(address: &str) -> Result<SocketAddr, Error> {
    address
        .to_socket_addrs()
        .map_err(|_| Error::Unreachable("its name has no address".into()))?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| Error::Unreachable("its name has no IPv4 address".into()))
}

fn within(patience: Duration, lookup: impl FnOnce() -> Result<SocketAddr, Error> + Send + 'static) -> Result<SocketAddr, Error> {
    let (answer, answered) = mpsc::channel();
    let started = thread::Builder::new().spawn(move || answer.send(lookup()));
    started.map_err(|error| Error::Unreachable(error.kind().to_string()))?;
    answered.recv_timeout(patience).unwrap_or_else(|_| Err(Error::Unreachable("the name server did not answer in time".into())))
}

fn session_key(version: Version, ours: &[u8; key::LENGTH], theirs: &[u8; key::LENGTH], key: &Key) -> Key {
    let mixed: [u8; key::LENGTH] = std::array::from_fn(|index| ours[index] ^ theirs[index]);
    if version == Version::V34 {
        return Key(cipher::seal_one_block(&mixed, key));
    }
    let nonce = std::array::from_fn(|index| ours[index]);
    let sealed = cipher::seal_with_tag(&mixed, &[], &nonce, key);
    Key(std::array::from_fn(|index| sealed[index]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_takes_no_more_data_has_stopped_answering() {
        let device = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = Link::open(&device.local_addr().unwrap().to_string()).unwrap();
        assert!(stream.write_timeout().unwrap().is_some());
        stream.set_write_timeout(Some(Duration::from_millis(50))).unwrap();
        let link = Link::start(stream, Version::V33, Key([0; key::LENGTH]), Instant::now()).unwrap();
        let mut writer = link.writer().unwrap();
        let much = Request { command: crate::frame::HEARTBEAT, text: vec![0; 1024 * 1024] };

        let failure = std::iter::repeat_with(|| writer.send(&much)).find_map(Result::err);

        assert_eq!(failure, Some(Error::Silent));
    }

    #[test]
    fn a_name_server_that_does_not_answer_makes_the_device_unreachable() {
        let (_never_answers, waits) = mpsc::channel::<()>();
        let lookup = move || {
            let _ = waits.recv();
            resolve("127.0.0.1:6668")
        };

        let failure = within(Duration::from_millis(50), lookup);

        assert_eq!(failure, Err(Error::Unreachable("the name server did not answer in time".into())));
    }

    #[test]
    fn agrees_with_tinytuya_on_the_key_of_a_session() {
        let key = Key::parse("0123456789abcdef").unwrap();
        let hex = |key: Key| key.0.map(|byte| format!("{byte:02x}")).concat();
        let session = |version| hex(session_key(version, b"client-nonce-16b", b"device-nonce-16b", &key));

        assert_eq!(session(Version::V34), "2ca44ab4f844696081da9686bab4fffd");
        assert_eq!(session(Version::V35), "6305f43e8304764d3a48ed9f33f99795");
    }
}
