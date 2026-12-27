use std::collections::BTreeMap;

use base64::{Engine, prelude::BASE64_STANDARD};
use md5::{Digest, Md5};
use serde_json::{Value, json};

use crate::crypt::{self, Secret};

pub const NEGOTIATE: u32 = 0x03;
pub const NEGOTIATE_REPLY: u32 = 0x04;
pub const NEGOTIATE_DONE: u32 = 0x05;
pub const SET: u32 = 0x07;
pub const REPORT: u32 = 0x08;
pub const PING: u32 = 0x09;
pub const GET: u32 = 0x0a;
pub const SET_V2: u32 = 0x0d;
pub const GET_V2: u32 = 0x10;
pub const FRESHEN: u32 = 0x12;

pub struct Call {
    pub kind: u32,
    pub number: u32,
    pub payload: Vec<u8>,
}

impl Call {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.payload).unwrap_or(Value::Null)
    }

    pub fn points(&self) -> BTreeMap<u8, Value> {
        let body = self.json();
        let points = if body["data"]["dps"].is_object() { &body["data"]["dps"] } else { &body["dps"] };
        let points = points.as_object().cloned().unwrap_or_default();
        points.into_iter().map(|(number, value)| (number.parse().unwrap(), value)).collect()
    }

    pub fn is_a_command(&self) -> bool {
        matches!(self.kind, SET | SET_V2) && self.points().values().any(|value| !value.is_null())
    }
}

#[derive(Default)]
pub struct Inbox(Vec<u8>);

impl Inbox {
    pub fn add(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub fn take(&mut self) -> Option<Vec<u8>> {
        let modern = self.0.get(2..4)? == [0x66, 0x99];
        let (size_at, overhead) = if modern { (14, 22) } else { (12, 16) };
        let size = u32::from_be_bytes(*self.0.get(size_at..)?.first_chunk()?) as usize + overhead;
        (self.0.len() >= size).then(|| self.0.drain(..size).collect())
    }
}

#[derive(Clone)]
pub struct Wire {
    generation: u8,
    paired: Secret,
    session: Secret,
    nonces: Option<([u8; 16], [u8; 16])>,
    counter: u32,
}

impl Wire {
    pub fn new(generation: u8, secret: Secret) -> Wire {
        Wire { generation, paired: secret, session: secret, nonces: None, counter: 0x4000 }
    }

    pub fn understand(&self, packet: &[u8]) -> Option<Call> {
        if self.generation == 35 { self.understand_modern(packet) } else { self.understand_classic(packet) }
    }

    fn understand_modern(&self, packet: &[u8]) -> Option<Call> {
        let end = packet.len().checked_sub(20)?;
        let (extra, nonce, sealed) = (packet.get(4..18)?, packet.get(18..30)?, packet.get(30..end)?);
        let tag = *packet[end..].first_chunk::<16>()?;
        let mut payload = crypt::unlock(&self.session, nonce.try_into().ok()?, extra, sealed, tag)?;
        let (number, kind) = (word(&packet[6..]), word(&packet[10..]));
        if matches!(kind, SET | SET_V2) {
            payload = payload.strip_prefix(b"3.5\0\0\0\0\0\0\0\0\0\0\0\0")?.to_vec();
        }
        Some(Call { kind, number, payload })
    }

    fn understand_classic(&self, packet: &[u8]) -> Option<Call> {
        let (number, kind) = (word(&packet[4..]), word(&packet[8..]));
        let check = if self.generation == 34 { 32 } else { 4 };
        let end = packet.len().checked_sub(check + 4)?;
        let genuine = if self.generation == 34 {
            crypt::hash(&self.session, &packet[..end])
        } else {
            crc32fast::hash(&packet[..end]).to_be_bytes().to_vec()
        };
        if genuine != packet[end..end + check] || packet[end + check..] != [0, 0, 0xaa, 0x55] {
            return None;
        }
        let body = packet.get(16..end)?;
        let sets = matches!(kind, SET | SET_V2);
        let payload = match self.generation {
            31 if kind == SET => {
                let sealed = body.strip_prefix(b"3.1")?;
                let (digest, sealed) = sealed.split_at_checked(16)?;
                let plain = [b"data=", sealed, b"||lpv=3.1||", &self.paired].concat();
                (digest == &hex(&Md5::digest(plain))[8..24]).then_some(())?;
                crypt::decrypt(&self.paired, &BASE64_STANDARD.decode(sealed).ok()?)?
            }
            31 => body.to_vec(),
            33 if sets => crypt::decrypt(&self.paired, body.strip_prefix(b"3.3\0\0\0\0\0\0\0\0\0\0\0\0")?)?,
            33 => crypt::decrypt(&self.paired, body)?,
            _ => {
                let plain = crypt::decrypt(&self.session, body)?;
                if sets { plain.strip_prefix(b"3.4\0\0\0\0\0\0\0\0\0\0\0\0")?.to_vec() } else { plain }
            }
        };
        Some(Call { kind, number, payload })
    }

    pub fn answer(&mut self, call: &Call, code: u32, payload: &[u8]) -> Vec<u8> {
        self.counter += 1;
        let number = if self.generation == 35 { self.counter } else { call.number };
        self.wrap(number, call.kind, code, payload, false)
    }

    pub fn push(&mut self, number: u8, value: Value) -> Vec<u8> {
        self.counter += 1;
        let points = json!({number.to_string(): value});
        let body = if self.generation >= 34 {
            json!({"protocol": 4, "t": 1, "data": {"dps": points}})
        } else {
            json!({"devId": "", "dps": points})
        };
        self.wrap(if self.generation == 35 { self.counter } else { 0 }, REPORT, 0, body.to_string().as_bytes(), true)
    }

    fn wrap(&self, number: u32, kind: u32, code: u32, payload: &[u8], marked: bool) -> Vec<u8> {
        let mark = format!("{}.{}", self.generation / 10, self.generation % 10);
        let marked_payload = || {
            if marked { [mark.as_bytes(), &[0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 1], payload].concat() } else { payload.to_vec() }
        };
        let body = match self.generation {
            35 => return modern(&self.session, number, kind, &[&code.to_be_bytes(), &marked_payload()[..]].concat()),
            _ if payload.is_empty() => Vec::new(),
            31 if marked => {
                [b"3.10123456789abcdef", BASE64_STANDARD.encode(crypt::encrypt(&self.paired, payload)).as_bytes()].concat()
            }
            31 => payload.to_vec(),
            33 if marked => {
                [mark.as_bytes(), &[0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 1], &crypt::encrypt(&self.paired, payload)].concat()
            }
            33 => crypt::encrypt(&self.paired, payload),
            _ => crypt::encrypt(&self.session, &marked_payload()),
        };
        classic((self.generation == 34).then_some(&self.session), number, kind, code, &body)
    }

    pub fn negotiate(&mut self, call: &Call) -> Option<Vec<u8>> {
        let theirs: [u8; 16] = call.payload.as_slice().try_into().ok()?;
        let ours = crypt::dice::<16>();
        self.nonces = Some((theirs, ours));
        let reply = Call { kind: NEGOTIATE_REPLY, number: call.number, payload: Vec::new() };
        Some(self.answer(&reply, 0, &[&ours[..], &crypt::hash(&self.paired, &theirs)].concat()))
    }

    pub fn settle(&mut self, call: &Call) -> bool {
        let Some((theirs, ours)) = self.nonces.take() else { return false };
        if call.payload != crypt::hash(&self.paired, &ours) {
            return false;
        }
        let mut mixed = theirs;
        mixed.iter_mut().zip(ours).for_each(|(byte, other)| *byte ^= other);
        self.session = if self.generation == 34 {
            crypt::encrypt_block(&self.paired, mixed)
        } else {
            let nonce = theirs.first_chunk().unwrap();
            crypt::lock(&self.paired, nonce, &[], &mixed).0.try_into().unwrap()
        };
        true
    }
}

pub fn modern(secret: &Secret, number: u32, kind: u32, plain: &[u8]) -> Vec<u8> {
    let nonce = crypt::dice::<12>();
    let size = plain.len() as u32 + 28;
    let extra = [&[0, 0], &number.to_be_bytes()[..], &kind.to_be_bytes(), &size.to_be_bytes()].concat();
    let (sealed, tag) = crypt::lock(secret, &nonce, &extra, plain);
    [&[0, 0, 0x66, 0x99], &extra[..], &nonce, &sealed, &tag, &[0, 0, 0x99, 0x66]].concat()
}

pub fn classic(signer: Option<&Secret>, number: u32, kind: u32, code: u32, body: &[u8]) -> Vec<u8> {
    let size = body.len() as u32 + if signer.is_some() { 40 } else { 12 };
    let words = [0x55aa, number, kind, size, code].map(u32::to_be_bytes).concat();
    let packet = [&words, body].concat();
    let check = match signer {
        Some(secret) => crypt::hash(secret, &packet),
        None => crc32fast::hash(&packet).to_be_bytes().to_vec(),
    };
    [&packet[..], &check, &[0, 0, 0xaa, 0x55]].concat()
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(*bytes.first_chunk().unwrap())
}

fn hex(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().flat_map(|byte| format!("{byte:02x}").into_bytes()).collect()
}
