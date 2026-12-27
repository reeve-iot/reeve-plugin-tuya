use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use if_addrs::IfAddr;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use socket2::{Domain, Socket, Type};

use crate::crypt::{self, Secret};
use crate::device::Options;
use crate::wire::{classic, modern};

const EVERY: Duration = Duration::from_secs(1);
const APP_PORT: u16 = 7000;
const SAY_HELLO: u32 = 0x25;
const HELLO: u32 = 0x13;

pub struct Announcer {
    socket: UdpSocket,
    id: String,
    version: String,
}

impl Announcer {
    pub fn open(options: &Options) -> io::Result<Announcer> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.set_reuse_port(true)?;
        socket.set_broadcast(true)?;
        socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, APP_PORT)).into())?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        Ok(Announcer { socket: socket.into(), id: options.id.clone(), version: options.version.clone() })
    }

    pub fn run(&self, stopped: impl Fn() -> bool) {
        let mut next = Instant::now();
        while !stopped() {
            if Instant::now() >= next {
                next = Instant::now() + EVERY;
                self.announce(if self.version == "3.1" { 6666 } else { 6667 });
            }
            if self.version == "3.5" && self.was_asked() {
                self.announce(APP_PORT);
            }
        }
    }

    fn announce(&self, port: u16) {
        for interface in if_addrs::get_if_addrs().unwrap_or_default() {
            if let IfAddr::V4(own) = interface.addr
                && let Some(all) = own.broadcast
            {
                let _ = self.socket.send_to(&self.packet(own.ip), (all, port));
            }
        }
    }

    fn packet(&self, own: Ipv4Addr) -> Vec<u8> {
        let hello = json!({
            "ip": own.to_string(), "gwId": self.id, "active": 2, "ablilty": 0, "encrypt": self.version != "3.1",
            "productKey": "keydeadbeef12345", "version": self.version
        });
        let hello = hello.to_string();
        match self.version.as_str() {
            "3.1" => classic(None, 0, 0, 0, hello.as_bytes()),
            "3.5" => modern(&secret(), 0, HELLO, &[&[0, 0, 0, 0], hello.as_bytes()].concat()),
            _ => classic(None, 0, HELLO, 0, &crypt::encrypt(&secret(), hello.as_bytes())),
        }
    }

    fn was_asked(&self) -> bool {
        let mut packet = [0; 2048];
        let Ok(length) = self.socket.recv(&mut packet) else { return false };
        let packet = &packet[..length];
        if length < 50 || packet[10..14] != SAY_HELLO.to_be_bytes() {
            return false;
        }
        let (nonce, tag) = (*packet[18..].first_chunk().unwrap(), *packet[length - 20..].first_chunk().unwrap());
        let question = crypt::unlock(&secret(), &nonce, &packet[4..18], &packet[30..length - 20], tag);
        question.and_then(|text| serde_json::from_slice::<Value>(&text).ok()).is_some_and(|text| text["from"] == "app")
    }
}

fn secret() -> Secret {
    Md5::digest(b"yGAdlopoPVldABfn").into()
}
