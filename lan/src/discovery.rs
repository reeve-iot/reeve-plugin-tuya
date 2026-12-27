use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use if_addrs::IfAddr;
use socket2::{Domain, Protocol, Socket, Type};

use crate::broadcast::{Announcement, question};

pub const PORTS: [u16; 3] = [6666, 6667, 7000];
const QUESTION_PORT: u16 = 7000;
const READ_TIMEOUT: Duration = Duration::from_millis(250);

pub(crate) struct Discovery {
    socket: UdpSocket,
    port: u16,
}

impl Discovery {
    pub fn open(port: u16) -> io::Result<Discovery> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        socket.set_reuse_port(true)?;
        socket.set_broadcast(true)?;
        socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
        socket.set_read_timeout(Some(READ_TIMEOUT))?;
        Ok(Discovery { socket: socket.into(), port })
    }

    pub fn asks(&self) -> bool {
        self.port == QUESTION_PORT
    }

    pub fn ask(&self) -> io::Result<()> {
        let mut failure = io::Error::from(io::ErrorKind::NetworkUnreachable);
        let mut asked = false;
        for interface in if_addrs::get_if_addrs()? {
            let IfAddr::V4(own) = &interface.addr else { continue };
            let Some(everyone) = own.broadcast.filter(|_| !interface.is_loopback()) else { continue };
            match self.socket.send_to(&question(own.ip), SocketAddrV4::new(everyone, QUESTION_PORT)) {
                Ok(_) => asked = true,
                Err(error) => failure = error,
            }
        }
        if asked { Ok(()) } else { Err(failure) }
    }

    pub fn receive(&self) -> io::Result<Option<Announcement>> {
        let mut buffer = [0u8; 4096];
        match self.socket.recv_from(&mut buffer) {
            Ok((length, SocketAddr::V4(sender))) => Ok(Announcement::parse(&buffer[..length], *sender.ip())),
            Ok(_) => Ok(None),
            Err(error)
                if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
