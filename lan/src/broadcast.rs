use std::net::Ipv4Addr;
use std::sync::LazyLock;

use md5::{Digest, Md5};
use serde_json::{Value, json};

use crate::Fields;
use crate::cipher;
use crate::frame::{self, ASK_FOR_DEVICES, Codec, Version};
use crate::key::Key;

static BROADCAST_KEY: LazyLock<Key> = LazyLock::new(|| Key(Md5::digest("yGAdlopoPVldABfn").into()));

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Announcement {
    pub id: String,
    pub version: String,
    pub address: Ipv4Addr,
}

impl Announcement {
    pub fn parse(packet: &[u8], sender: Ipv4Addr) -> Option<Announcement> {
        if sender.is_loopback() || sender.is_multicast() || sender.is_unspecified() || sender.is_broadcast() {
            return None;
        }
        let fields = open(packet)?;
        let text = |name: &str| fields.get(name).and_then(Value::as_str);
        let id = text("gwId").filter(|id| is_device_id(id))?;
        Some(Announcement { id: id.to_owned(), version: text("version")?.to_owned(), address: sender })
    }
}

fn open(packet: &[u8]) -> Option<Fields> {
    if frame::length(packet).ok()?? != packet.len() {
        return None;
    }
    let version = if frame::is_new(packet) { Version::V35 } else { Version::V31 };
    let text = Codec::new(version, *BROADCAST_KEY).read(packet).ok()?.text;
    let text = if text.starts_with(b"{") { text } else { cipher::open_blocks(&text, &BROADCAST_KEY)? };
    serde_json::Deserializer::from_slice(&text).into_iter().next()?.ok()
}

pub(crate) fn question(asker: Ipv4Addr) -> Vec<u8> {
    let text = json!({"from": "app", "ip": asker.to_string()}).to_string();
    Codec::new(Version::V35, *BROADCAST_KEY).write_plain(ASK_FOR_DEVICES, text.as_bytes())
}

pub fn is_device_id(id: &str) -> bool {
    (10..=32).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENDER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 77);

    fn bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
    }

    #[test]
    fn reads_the_announcements_that_tinytuya_packs_and_believes_only_the_sender_about_the_address() {
        for (version, packet) in [
            (
                "3.1",
                "000055aa00000000000000000000004f000000007b226970223a223139322e302e322e3230222c2267774964223a226266303030303030303030303073696d756c61746f72222c2276657273696f6e223a22332e31227de795f2f20000aa55",
            ),
            (
                "3.3",
                "000055aa00000000000000130000005c0000000095711497a75677fa4f6cbbc2e7eb0774929c835379f1f93793a89ff7f18a0990806874eab51bca7dd5a8be4f7da919127f5f779a86940c3a75cb4cdf1bfcb456768ffc6ab334859566b8db83b5bc2215928f0dbc0000aa55",
            ),
            (
                "3.5",
                "0000669900000000000000000013000000636e6f6e63652d3132333435362f2393bfe98de7f1768506a64e41b9bf56f6914e3e2721450f5455980a719d339a5d5d190484aba899b0fab7832b45bcddcba2751e30af6c2531091bebb99ded99d5144a3c5b1e7c240725b69d8630349ee464752f0da500009966",
            ),
        ] {
            let expected = Announcement { id: "bf00000000000simulator".into(), version: version.into(), address: SENDER };

            assert_eq!(Announcement::parse(&bytes(packet), SENDER), Some(expected));
            assert_eq!(Announcement::parse(&bytes(packet), Ipv4Addr::LOCALHOST), None);
        }
    }

    #[test]
    fn ignores_its_own_question_and_anything_else() {
        assert_eq!(Announcement::parse(&question(SENDER), SENDER), None);
        assert_eq!(Announcement::parse(b"hello", SENDER), None);
        assert_eq!(Announcement::parse(&[], SENDER), None);
    }

    #[test]
    fn a_device_id_has_only_letters_and_digits() {
        assert!(is_device_id("bf00000000000simulator") && is_device_id("01234567890123456789"));
        for id in ["", "short", "bf0000000000 simulator", "bf000000000000000000000000000000000"] {
            assert!(!is_device_id(id), "{id}");
        }
    }
}
