use base64::{Engine, engine::general_purpose::STANDARD};
use md5::{Digest, Md5};

use crate::Error;
use crate::cipher::{self, NONCE, TAG};
use crate::key::Key;

pub const START_SESSION: u32 = 3;
pub const ANSWER_SESSION: u32 = 4;
pub const FINISH_SESSION: u32 = 5;
pub const CONTROL: u32 = 7;
pub const HEARTBEAT: u32 = 9;
pub const QUERY: u32 = 10;
pub const NEW_CONTROL: u32 = 13;
pub const NEW_QUERY: u32 = 16;
pub const REFRESH: u32 = 18;
pub const ASK_FOR_DEVICES: u32 = 37;

const WITHOUT_VERSION: [u32; 7] = [START_SESSION, ANSWER_SESSION, FINISH_SESSION, HEARTBEAT, QUERY, NEW_QUERY, REFRESH];

const OLD_PREFIX: [u8; 4] = [0, 0, 0x55, 0xaa];
const OLD_SUFFIX: [u8; 4] = [0, 0, 0xaa, 0x55];
const OLD_HEADER: usize = 16;
const NEW_PREFIX: [u8; 4] = [0, 0, 0x66, 0x99];
const NEW_SUFFIX: [u8; 4] = [0, 0, 0x99, 0x66];
const NEW_HEADER: usize = 18;
const SUFFIX: usize = 4;
const CHECKSUM: usize = 4;
const SIGNATURE: usize = 32;
const CODE: usize = 4;
const VERSION_HEADER: usize = 15;
const VERSION_NAME: usize = 3;
const DIGEST: usize = 16;
const LONGEST_BODY: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    V31,
    V33,
    V34,
    V35,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        [Version::V31, Version::V33, Version::V34, Version::V35].into_iter().find(|version| version.name() == text)
    }

    pub fn name(self) -> &'static str {
        match self {
            Version::V31 => "3.1",
            Version::V33 => "3.3",
            Version::V34 => "3.4",
            Version::V35 => "3.5",
        }
    }

    pub(crate) fn has_sessions(self) -> bool {
        matches!(self, Version::V34 | Version::V35)
    }

    fn header(self) -> [u8; VERSION_HEADER] {
        let mut header = [0; VERSION_HEADER];
        header[..VERSION_NAME].copy_from_slice(self.name().as_bytes());
        header
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Message {
    pub command: u32,
    pub sequence: u32,
    pub code: u32,
    pub text: Vec<u8>,
}

#[derive(Clone)]
pub(crate) struct Codec {
    version: Version,
    key: Key,
    sequence: u32,
}

impl Codec {
    pub fn new(version: Version, key: Key) -> Codec {
        Codec { version, key, sequence: 0 }
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn change_key(&mut self, key: Key) {
        self.key = key;
    }

    pub fn write(&mut self, command: u32, text: &[u8]) -> (u32, Vec<u8>) {
        self.sequence = self.sequence.wrapping_add(1);
        (self.sequence, self.pack(command, text, cipher::random()))
    }

    pub fn write_plain(&self, command: u32, text: &[u8]) -> Vec<u8> {
        self.pack_new(command, text, cipher::random())
    }

    fn pack(&self, command: u32, text: &[u8], nonce: [u8; NONCE]) -> Vec<u8> {
        let with_version = !WITHOUT_VERSION.contains(&command);
        let version = if with_version { &self.version.header()[..] } else { &[] };
        match self.version {
            Version::V31 if command == CONTROL => self.pack_old(command, &self.wrap_old_control(text)),
            Version::V31 => self.pack_old(command, text),
            Version::V33 => self.pack_old(command, &[version, &cipher::seal_blocks(text, &self.key)].concat()),
            Version::V34 => self.pack_old(command, &cipher::seal_blocks(&[version, text].concat(), &self.key)),
            Version::V35 => self.pack_new(command, &[version, text].concat(), nonce),
        }
    }

    fn pack_old(&self, command: u32, body: &[u8]) -> Vec<u8> {
        let length = body.len() + self.check_length() + SUFFIX;
        let mut frame = OLD_PREFIX.to_vec();
        for number in [self.sequence, command, length as u32] {
            frame.extend(number.to_be_bytes());
        }
        frame.extend(body);
        match self.version {
            Version::V34 => frame.extend(cipher::sign(&frame, &self.key)),
            _ => frame.extend(crc32fast::hash(&frame).to_be_bytes()),
        }
        frame.extend(OLD_SUFFIX);
        frame
    }

    fn pack_new(&self, command: u32, text: &[u8], nonce: [u8; NONCE]) -> Vec<u8> {
        let mut frame = NEW_PREFIX.to_vec();
        frame.extend([0, 0]);
        for number in [self.sequence, command, (NONCE + text.len() + TAG) as u32] {
            frame.extend(number.to_be_bytes());
        }
        let sealed = cipher::seal_with_tag(text, &frame[NEW_PREFIX.len()..], &nonce, &self.key);
        frame.extend(nonce);
        frame.extend(sealed);
        frame.extend(NEW_SUFFIX);
        frame
    }

    fn wrap_old_control(&self, text: &[u8]) -> Vec<u8> {
        let data = STANDARD.encode(cipher::seal_blocks(text, &self.key));
        let digest = Md5::new().chain_update(format!("data={data}||lpv=3.1||")).chain_update(self.key.0).finalize();
        let digest: String = digest[4..12].iter().map(|byte| format!("{byte:02x}")).collect();
        format!("3.1{digest}{data}").into_bytes()
    }

    fn check_length(&self) -> usize {
        if self.version == Version::V34 { SIGNATURE } else { CHECKSUM }
    }

    pub fn read(&self, frame: &[u8]) -> Result<Message, Error> {
        if self.version == Version::V35 { self.read_new(frame) } else { self.read_old(frame) }
    }

    fn read_old(&self, frame: &[u8]) -> Result<Message, Error> {
        let rest = frame.strip_prefix(&OLD_PREFIX).and_then(|rest| rest.strip_suffix(&OLD_SUFFIX)).ok_or(Error::Unreadable)?;
        let signed = frame.len() - SUFFIX - self.check_length().min(rest.len());
        let (signed, check) = frame[..frame.len() - SUFFIX].split_at(signed);
        let is_genuine = match self.version {
            Version::V34 => cipher::is_signed(signed, check, &self.key),
            _ => check == crc32fast::hash(signed).to_be_bytes(),
        };
        if !is_genuine {
            return Err(if self.version == Version::V34 { Error::KeyWrong } else { Error::Unreadable });
        }
        let body = signed.get(OLD_HEADER + CODE..).ok_or(Error::Unreadable)?;
        Ok(Message {
            sequence: number(frame, 4),
            command: number(frame, 8),
            code: number(frame, OLD_HEADER),
            text: self.open(body)?,
        })
    }

    fn open(&self, body: &[u8]) -> Result<Vec<u8>, Error> {
        if body.is_empty() {
            return Ok(Vec::new());
        }
        let name = self.version.name().as_bytes();
        match self.version {
            Version::V31 => match body.strip_prefix(name).and_then(|rest| rest.get(DIGEST..)) {
                Some(data) => {
                    let data = STANDARD.decode(data).map_err(|_| Error::Unreadable)?;
                    cipher::open_blocks(&data, &self.key).ok_or(Error::KeyWrong)
                }
                None => Ok(body.to_vec()),
            },
            Version::V33 => {
                let data = if body.starts_with(name) { body.get(VERSION_HEADER..).ok_or(Error::Unreadable)? } else { body };
                cipher::open_blocks(data, &self.key).ok_or(Error::KeyWrong)
            }
            Version::V34 | Version::V35 => {
                let text = cipher::open_blocks(body, &self.key).ok_or(Error::KeyWrong)?;
                Ok(self.without_version(text))
            }
        }
    }

    fn read_new(&self, frame: &[u8]) -> Result<Message, Error> {
        let is_whole = frame.starts_with(&NEW_PREFIX) && frame.ends_with(&NEW_SUFFIX);
        if !is_whole || frame.len() < NEW_HEADER + NONCE + TAG + SUFFIX {
            return Err(Error::Unreadable);
        }
        let (header, rest) = frame[..frame.len() - SUFFIX].split_at(NEW_HEADER);
        let (nonce, sealed) = rest.split_first_chunk::<NONCE>().ok_or(Error::Unreadable)?;
        let text = cipher::open_with_tag(sealed, &header[NEW_PREFIX.len()..], nonce, &self.key).ok_or(Error::KeyWrong)?;
        let (code, text) = match text.split_first_chunk::<CODE>() {
            Some((code @ [0, ..], text)) => (u32::from_be_bytes(*code), text.to_vec()),
            _ => (0, text),
        };
        Ok(Message { sequence: number(frame, 6), command: number(frame, 10), code, text: self.without_version(text) })
    }

    fn without_version(&self, mut text: Vec<u8>) -> Vec<u8> {
        if text.starts_with(self.version.name().as_bytes()) && text.len() >= VERSION_HEADER {
            text.drain(..VERSION_HEADER);
        }
        text
    }
}

pub(crate) fn length(start: &[u8]) -> Result<Option<usize>, Error> {
    let known = start.len().min(OLD_PREFIX.len());
    let (header, after) = if start[..known] == OLD_PREFIX[..known] {
        (OLD_HEADER, 0)
    } else if start[..known] == NEW_PREFIX[..known] {
        (NEW_HEADER, SUFFIX)
    } else {
        return Err(Error::Unreadable);
    };
    if start.len() < header {
        return Ok(None);
    }
    match number(start, header - 4) as usize {
        body if body > LONGEST_BODY => Err(Error::Unreadable),
        body => Ok(Some(header + body + after)),
    }
}

pub(crate) fn is_new(frame: &[u8]) -> bool {
    frame.starts_with(&NEW_PREFIX)
}

fn number(frame: &[u8], at: usize) -> u32 {
    frame[at..at + 4].try_into().map_or(0, u32::from_be_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = br#"{"dps":{"1":true}}"#;

    fn key() -> Key {
        Key::parse("0123456789abcdef").unwrap()
    }

    fn bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
    }

    #[test]
    fn writes_the_frames_that_tinytuya_writes() {
        for (version, command, frame) in [
            (
                Version::V31,
                CONTROL,
                "000055aa000000010000000700000047332e3139623362656539343436303436353339776e37675034766b6765597a494e3539787574436c6d5168587a5a62446131724b736a3673567364514c303daff4f06b0000aa55",
            ),
            (Version::V31, QUERY, "000055aa000000010000000a0000001a7b22647073223a7b2231223a747275657d7d0443fdf10000aa55"),
            (
                Version::V33,
                CONTROL,
                "000055aa000000010000000700000037332e33000000000000000000000000c27ee03f8be481e63320de7dc6eb429664215f365b0dad6b2ac8fab15b1d40bda72fbba70000aa55",
            ),
            (
                Version::V33,
                QUERY,
                "000055aa000000010000000a00000028c27ee03f8be481e63320de7dc6eb429664215f365b0dad6b2ac8fab15b1d40bd419996e10000aa55",
            ),
            (
                Version::V34,
                NEW_CONTROL,
                "000055aa000000010000000d000000544490b05d74be9368c24a038cbaeded8e41fb8ef70a70a27b93a7e74ffe75426303000aeb4ff51d29188f82e4a162a1f6a99f3c05d00c2044a6ad87d2cfd654b4d8ab141662d2f54fce4be795ace39b1f0000aa55",
            ),
            (
                Version::V34,
                NEW_QUERY,
                "000055aa000000010000001000000044c27ee03f8be481e63320de7dc6eb429664215f365b0dad6b2ac8fab15b1d40bd4f9d19d09691d363b06539b705a84c9b755791b27fa01a7bfc47ef8355ec48280000aa55",
            ),
            (
                Version::V35,
                NEW_CONTROL,
                "000066990000000000010000000d0000003d6e6f6e63652d3132333435366c94f6a7a4859e02366e4da38becfbcfc7e882a831d4151609e0c9180cba1af16d7f30a58588434a11a889014fcde7e25f00009966",
            ),
        ] {
            let codec = Codec { version, key: key(), sequence: 1 };

            assert_eq!(codec.pack(command, TEXT, *b"nonce-123456"), bytes(frame), "{version:?} {command}");
        }
    }

    #[test]
    fn reads_the_reports_that_tinytuya_packs() {
        for (version, sequence, frame) in [
            (
                Version::V31,
                0,
                "000055aa00000000000000080000004b00000000332e3130303030303030303030303030303030776e37675034766b6765597a494e3539787574436c6d5168587a5a62446131724b736a3673567364514c303d197c74970000aa55",
            ),
            (
                Version::V33,
                0,
                "000055aa00000000000000080000003b00000000332e33000000000000000900000001c27ee03f8be481e63320de7dc6eb429664215f365b0dad6b2ac8fab15b1d40bd52ef5e6c0000aa55",
            ),
            (
                Version::V34,
                5,
                "000055aa00000005000000080000005800000000a73e1f15fe02c91ac6ea3a7c4472071341fb8ef70a70a27b93a7e74ffe75426303000aeb4ff51d29188f82e4a162a1f6f8e331c2929be0e15b7771eef700da2b0e360e2d264af78fcd65a96e1bc9aaaa0000aa55",
            ),
            (
                Version::V35,
                7,
                "0000669900000000000700000008000000416e6f6e63652d3132333435365fbac3a797abab02366e4da38becf2b4e58cf3a0318a1e471af8884e4fed45f862aa7184b70085176d2d758639f076162f5c0ec69a00009966",
            ),
        ] {
            let frame = bytes(frame);
            assert_eq!(length(&frame), Ok(Some(frame.len())));

            let message = Codec::new(version, key()).read(&frame).unwrap();
            assert_eq!(message, Message { command: 8, sequence, code: 0, text: TEXT.to_vec() }, "{version:?}");

            let stranger = Codec::new(version, Key::parse("fedcba9876543210").unwrap()).read(&frame);
            assert_eq!(stranger, Err(Error::KeyWrong), "{version:?}");
        }
    }

    #[test]
    fn refuses_a_damaged_frame() {
        for version in [Version::V31, Version::V33, Version::V34, Version::V35] {
            let codec = Codec::new(version, key());
            let whole = codec.pack(CONTROL, TEXT, cipher::random());
            for at in 0..whole.len() {
                let mut damaged = whole.clone();
                damaged[at] ^= 1;
                assert!(codec.read(&damaged).is_err(), "{version:?} with byte {at} changed");
                assert!(codec.read(&whole[..at]).is_err(), "{version:?} cut after {at} bytes");
            }
        }
    }

    #[test]
    fn waits_for_the_rest_of_a_frame_and_refuses_what_is_none() {
        let frame = Codec::new(Version::V35, key()).pack(QUERY, TEXT, cipher::random());

        assert_eq!(length(&[]), Ok(None));
        assert_eq!(length(&frame[..NEW_HEADER - 1]), Ok(None));
        assert_eq!(length(&frame[..NEW_HEADER]), Ok(Some(frame.len())));
        assert_eq!(length(b"HTTP/1.1"), Err(Error::Unreadable));
        assert_eq!(length(&[OLD_PREFIX, [0; 4], [0; 4], [0xff; 4]].concat()), Err(Error::Unreadable));
    }
}
