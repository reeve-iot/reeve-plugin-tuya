use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::Error;

const PATIENCE: Duration = Duration::from_secs(15);

type Answer = Result<SocketAddr, Error>;

#[derive(Default)]
pub(crate) struct Lookup {
    running: Option<Receiver<Answer>>,
}

impl Lookup {
    pub fn find(&mut self, address: &str) -> Answer {
        if let Ok(known) = address.parse() {
            return Ok(known);
        }
        let name = address.to_owned();
        self.answer(PATIENCE, move || resolve(&name))
    }

    fn answer(&mut self, patience: Duration, lookup: impl FnOnce() -> Answer + Send + 'static) -> Answer {
        let running = match self.running.take() {
            Some(running) => running,
            None => start(lookup)?,
        };
        match running.recv_timeout(patience) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                self.running = Some(running);
                Err(Error::Unreachable("the name server did not answer in time".into()))
            }
            Err(RecvTimeoutError::Disconnected) => Err(Error::Unreachable("its name could not be looked up".into())),
        }
    }
}

fn start(lookup: impl FnOnce() -> Answer + Send + 'static) -> Result<Receiver<Answer>, Error> {
    let (answer, running) = mpsc::channel();
    let started = thread::Builder::new().spawn(move || answer.send(lookup()));
    started.map(|_| running).map_err(|error| Error::Unreachable(error.kind().to_string()))
}

fn resolve(address: &str) -> Answer {
    address
        .to_socket_addrs()
        .map_err(|_| Error::Unreachable("its name has no address".into()))?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| Error::Unreachable("its name has no IPv4 address".into()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Sender;

    use super::*;

    const LONG: Duration = Duration::from_secs(60);
    const SHORT: Duration = Duration::from_millis(20);

    fn held(port: u16) -> (Receiver<()>, Sender<()>, impl FnOnce() -> Answer + Send + 'static) {
        let (tell, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let lookup = move || {
            tell.send(()).unwrap();
            released.recv().unwrap();
            Ok(SocketAddr::from(([192, 0, 2, 20], port)))
        };
        (started, release, lookup)
    }

    fn port(answer: Answer) -> u16 {
        answer.unwrap().port()
    }

    #[test]
    fn an_answer_that_comes_late_but_in_time_is_taken() {
        let (started, release, lookup) = held(1);
        let name_server = thread::spawn(move || {
            started.recv().unwrap();
            release.send(()).unwrap();
        });

        assert_eq!(port(Lookup::default().answer(LONG, lookup)), 1);
        name_server.join().unwrap();
    }

    #[test]
    fn a_name_server_that_does_not_answer_makes_the_device_unreachable() {
        let (_started, _release, lookup) = held(1);

        let failure = Lookup::default().answer(SHORT, lookup);

        assert_eq!(failure, Err(Error::Unreachable("the name server did not answer in time".into())));
    }

    #[test]
    fn the_next_attempt_takes_the_answer_of_a_lookup_that_is_still_running() {
        let mut lookup = Lookup::default();
        let (_started, release, slow) = held(1);
        assert!(lookup.answer(SHORT, slow).is_err());

        release.send(()).unwrap();

        assert_eq!(port(lookup.answer(LONG, || Ok(SocketAddr::from(([192, 0, 2, 20], 2))))), 1);
        assert_eq!(port(lookup.answer(LONG, || Ok(SocketAddr::from(([192, 0, 2, 20], 3))))), 3);
    }

    #[test]
    fn a_name_is_resolved_to_its_ipv4_address() {
        assert_eq!(Lookup::default().find("localhost:6668"), Ok(SocketAddr::from(([127, 0, 0, 1], 6668))));
    }
}
