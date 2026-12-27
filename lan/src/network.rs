use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::broadcast::Announcement;
use crate::discovery::{Discovery, PORTS};
use crate::frame::{CONTROL, Message, NEW_CONTROL, NEW_QUERY, QUERY, Version};
use crate::key::Key;
use crate::link::{Link, Writer};
use crate::lookup::Lookup;
use crate::request::{self, Request};
use crate::state::{Change, Kind, Reading, State};
use crate::turns::Turns;
use crate::{Error, Fields};

pub const DEVICE_PORT: u16 = 6668;
pub const MOST_STRANGERS: usize = 64;
const VERSIONS_TO_TRY: [Version; 4] = [Version::V33, Version::V34, Version::V35, Version::V31];
const PATIENCE_FOR_THE_STATE: Duration = Duration::from_secs(5);
const PATIENCE_FOR_AN_ANSWER: Duration = Duration::from_secs(5);
const PATIENCE_TO_STOP: Duration = Duration::from_secs(1);
const LONGEST_PAUSE_BETWEEN_QUESTIONS: Duration = Duration::from_secs(60);
const PAUSE_AFTER_A_LOST_LINK: Duration = Duration::from_secs(1);
const FAILURES_UNTIL_OFFLINE: usize = 3;
const FAILURES_WITHOUT_AN_ADDRESS: usize = 30;
const SILENT_ROUNDS_UNTIL_LOST: u8 = 2;
const ROUNDS_BETWEEN_QUERIES: u32 = 6;
const STACK_OF_A_THREAD: usize = 512 * 1024;
const POINTS_ARE_NOT_VALID: &[u8] = b"data unvalid";

#[derive(Debug, Clone)]
pub struct KnownDevice {
    pub id: String,
    pub key: Key,
    pub address: Option<String>,
    pub kind: Option<Kind>,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub devices: Vec<KnownDevice>,
    pub poll_interval: Duration,
    pub broadcasts: bool,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Reported { id: String, reading: Reading },
    Online { id: String },
    Offline { id: String, reason: Error },
    StillOffline { id: String, reason: Error },
    Problem { id: String, reason: Error },
    Solved { id: String },
    Lost { id: String, reason: Error },
    Stranger { id: String },
}

pub struct Network {
    inner: Arc<Inner>,
}

impl Network {
    pub fn start(settings: Settings, sink: impl Fn(Event) + Send + Sync + 'static) -> io::Result<Network> {
        let port = settings.port;
        let devices = settings.devices.into_iter().map(|known| (known.id.clone(), Arc::new(Device::new(known, port)))).collect();
        let inner = Arc::new(Inner {
            devices,
            port,
            strangers: Mutex::default(),
            running: Mutex::default(),
            ended: Condvar::new(),
            deaf: Mutex::default(),
            stopped: Mutex::new(false),
            stopping: Condvar::new(),
            poll_interval: settings.poll_interval,
            sink: Box::new(sink),
        });
        let network = Network { inner };
        if let Err(error) = network.begin(settings.broadcasts) {
            network.stop();
            return Err(error);
        }
        Ok(network)
    }

    fn begin(&self, broadcasts: bool) -> io::Result<()> {
        for device in self.inner.devices.values() {
            let device = device.clone();
            self.inner.spawn(move |inner| inner.stay_connected(&device))?;
        }
        for port in PORTS.into_iter().filter(|_| broadcasts) {
            self.inner.spawn(move |inner| inner.listen(port))?;
        }
        Ok(())
    }

    pub fn change(&self, id: &str, change: &Change, given_up: impl Fn() -> bool) -> Result<(), Error> {
        self.inner.change(id, change, given_up)
    }

    pub fn repeat_reports(&self) {
        for (id, device) in &self.inner.devices {
            let live = lock(&device.live);
            let id = id.clone();
            if let Some(reading) = &live.reported {
                self.inner.emit(Event::Reported { id: id.clone(), reading: reading.clone() });
            }
            match &live.presence {
                Presence::Unknown => {}
                Presence::Online => self.inner.emit(Event::Online { id }),
                Presence::Offline(reason) => self.inner.emit(Event::Offline { id, reason: reason.clone() }),
            }
        }
    }

    pub fn devices_without_state(&self) -> Vec<String> {
        let silent = |device: &&Arc<Device>| lock(&device.live).reported.is_none();
        self.inner.devices.values().filter(silent).map(|device| device.known.id.clone()).collect()
    }

    pub fn deaf(&self) -> Option<String> {
        let deaf = lock(&self.inner.deaf);
        let (port, reason) = deaf.iter().next()?;
        Some(format!("UDP port {port}: {reason}"))
    }

    pub fn stop(&self) {
        *lock(&self.inner.stopped) = true;
        self.inner.stopping.notify_all();
        for device in self.inner.devices.values() {
            lock(&device.live).hang_up_for(Error::Stopped);
        }
        let running = lock(&self.inner.running);
        drop(self.inner.ended.wait_timeout_while(running, PATIENCE_TO_STOP, |running| *running > 0));
    }
}

struct Device {
    known: KnownDevice,
    turns: Turns,
    live: Mutex<Live>,
}

impl Device {
    fn new(known: KnownDevice, port: u16) -> Device {
        let address = known
            .address
            .as_ref()
            .map(|address| if address.contains(':') { address.clone() } else { format!("{address}:{port}") });
        let live = Live { address, state: State::new(known.kind), ..Live::default() };
        Device { known, turns: Turns::default(), live: Mutex::new(live) }
    }
}

#[derive(Default)]
enum Presence {
    #[default]
    Unknown,
    Online,
    Offline(Error),
}

#[derive(Default)]
struct Live {
    address: Option<String>,
    announced: Option<String>,
    proven: Option<Version>,
    tried: usize,
    asks_by_number: bool,
    state: State,
    reported: Option<Reading>,
    presence: Presence,
    failures: usize,
    problem: Option<Error>,
    is_steady: bool,
    socket: Option<TcpStream>,
    closed_for: Option<Error>,
    writer: Option<Writer>,
    pending: Option<Pending>,
}

struct Pending {
    sequence: u32,
    command: u32,
    wanted: Fields,
    seen: Fields,
    is_acknowledged: bool,
    progress: Sender<Progress>,
}

enum Progress {
    Acknowledged,
    Reported,
    Refused(u32),
    Lost(Error),
}

impl Pending {
    fn is_refused_by(&self, message: &Message, version: Version) -> bool {
        message.code != 0 && (version == Version::V35 || message.sequence == self.sequence)
    }

    fn see(&mut self, points: &Fields) -> bool {
        self.seen.extend(points.clone());
        self.wanted.iter().all(|(point, wanted)| self.seen.get(point).is_some_and(|seen| is_same(seen, wanted)))
    }
}

struct Inner {
    devices: BTreeMap<String, Arc<Device>>,
    port: u16,
    strangers: Mutex<HashSet<String>>,
    running: Mutex<usize>,
    ended: Condvar,
    deaf: Mutex<HashMap<u16, String>>,
    stopped: Mutex<bool>,
    stopping: Condvar,
    poll_interval: Duration,
    sink: Box<dyn Fn(Event) + Send + Sync>,
}

struct Running(Arc<Inner>);

impl Drop for Running {
    fn drop(&mut self) {
        *lock(&self.0.running) -= 1;
        self.0.ended.notify_all();
    }
}

impl Inner {
    fn emit(&self, event: Event) {
        if !self.is_stopped() {
            (self.sink)(event);
        }
    }

    fn spawn(self: &Arc<Self>, work: impl FnOnce(&Inner) + Send + 'static) -> io::Result<()> {
        let inner = self.clone();
        *lock(&self.running) += 1;
        let running = Running(self.clone());
        let work = move || {
            let _running = running;
            work(&inner);
        };
        std::thread::Builder::new().stack_size(STACK_OF_A_THREAD).spawn(work).map(drop)
    }

    fn stops_within(&self, wait: Duration) -> bool {
        let stopped = lock(&self.stopped);
        *self.stopping.wait_timeout_while(stopped, wait, |stopped| !*stopped).unwrap_or_else(PoisonError::into_inner).0
    }

    fn is_stopped(&self) -> bool {
        *lock(&self.stopped)
    }

    fn listen(&self, port: u16) {
        let mut pause = Duration::from_secs(1);
        while !self.is_stopped() {
            let failure = match Discovery::open(port) {
                Ok(discovery) => self.hear_everything(port, &discovery),
                Err(error) => Some(error),
            };
            if let Some(error) = failure {
                lock(&self.deaf).insert(port, error.to_string());
                self.stops_within(pause);
                pause = (pause * 2).min(LONGEST_PAUSE_BETWEEN_QUESTIONS);
            }
        }
    }

    fn hear_everything(&self, port: u16, discovery: &Discovery) -> Option<io::Error> {
        let mut pause = Duration::from_secs(1);
        let mut next_question = Instant::now();
        while !self.is_stopped() {
            if discovery.asks() && Instant::now() >= next_question {
                if let Err(error) = discovery.ask() {
                    return Some(error);
                }
                next_question = Instant::now() + pause;
                pause = (pause * 2).min(LONGEST_PAUSE_BETWEEN_QUESTIONS);
            }
            lock(&self.deaf).remove(&port);
            match discovery.receive() {
                Ok(Some(announcement)) => self.hear(announcement),
                Ok(None) => {}
                Err(error) => return Some(error),
            }
        }
        None
    }

    fn hear(&self, announcement: Announcement) {
        let Some(device) = self.devices.get(&announcement.id) else { return self.meet(announcement.id) };
        let mut live = lock(&device.live);
        if device.known.address.is_none() {
            if live.address.is_none() {
                live.failures = 0;
            }
            live.address = Some(format!("{}:{}", announcement.address, self.port));
        }
        live.announced = Some(announcement.version);
    }

    fn meet(&self, id: String) {
        let mut strangers = lock(&self.strangers);
        if strangers.len() < MOST_STRANGERS && strangers.insert(id.clone()) {
            self.emit(Event::Stranger { id });
        }
    }

    fn stay_connected(&self, device: &Device) {
        let mut lookup = Lookup::default();
        loop {
            let mut knows_the_state = false;
            let Err(reason) = self.converse(device, &mut lookup, &mut knows_the_state);
            if self.is_stopped() || self.stops_within(self.part(device, reason, knows_the_state)) {
                return;
            }
        }
    }

    fn converse(&self, device: &Device, lookup: &mut Lookup, knows_the_state: &mut bool) -> Result<Infallible, Error> {
        let (address, version) = {
            let live = lock(&device.live);
            (live.address.clone().ok_or(Error::AddressUnknown)?, live.version()?)
        };
        let target = lookup.find(&address)?;
        if self.is_stopped() {
            return Err(Error::Stopped);
        }
        let stream = Link::open(target)?;
        lock(&device.live).socket = stream.try_clone().ok();
        if self.is_stopped() {
            return Err(Error::Closed);
        }
        let patience = Instant::now() + PATIENCE_FOR_THE_STATE;
        let mut link = Link::start(stream, version, device.known.key, patience)?;
        {
            let mut live = lock(&device.live);
            live.writer = Some(link.writer()?);
            live.ask_for_the_state(&device.known.id)?;
        }

        let mut was_answered = false;
        let mut silent_rounds = 0;
        let mut round = 0;
        let mut next_round = patience;
        loop {
            match link.next(next_round) {
                Err(Error::KeyWrong) if *knows_the_state => {}
                Err(reason) => return Err(reason),
                Ok(Some(message)) => {
                    silent_rounds = 0;
                    was_answered = true;
                    if self.take(device, &message, version)? && !*knows_the_state {
                        *knows_the_state = true;
                        next_round = Instant::now() + self.poll_interval;
                    }
                }
                Ok(None) if !*knows_the_state => return Err(if was_answered { Error::NoState } else { Error::NotAccepted }),
                Ok(None) if silent_rounds == SILENT_ROUNDS_UNTIL_LOST => return Err(Error::Silent),
                Ok(None) => {
                    silent_rounds += 1;
                    round += 1;
                    next_round = Instant::now() + self.poll_interval;
                    self.keep_alive(device, round)?;
                }
            }
        }
    }

    fn part(&self, device: &Device, reason: Error, knows_the_state: bool) -> Duration {
        let mut live = lock(&device.live);
        live.writer = None;
        live.socket = None;
        let closed_for = live.closed_for.take();
        let reason = if reason == Error::Closed { closed_for.unwrap_or(reason) } else { reason };
        let reason = if reason == Error::Closed && !knows_the_state { Error::NotAccepted } else { reason };
        live.fail_the_command(&reason);
        if knows_the_state {
            self.emit(Event::Lost { id: device.known.id.clone(), reason: reason.clone() });
        }
        let short_pause = PAUSE_AFTER_A_LOST_LINK.min(self.poll_interval);
        if std::mem::take(&mut live.is_steady) {
            live.failures = 0;
            return short_pause;
        }
        live.failures += 1;
        let guesses = live.announced.is_none() && live.proven.is_none();
        let (reason, patience, pause) = match reason {
            Error::AddressUnknown => (reason, FAILURES_WITHOUT_AN_ADDRESS, short_pause),
            Error::Unreachable(_) => (reason, FAILURES_UNTIL_OFFLINE, self.poll_interval),
            _ if guesses => {
                live.tried += 1;
                (Error::NotAccepted, VERSIONS_TO_TRY.len(), short_pause)
            }
            Error::KeyWrong | Error::UnsupportedVersion(_) => (reason, 1, self.poll_interval),
            _ => (reason, FAILURES_UNTIL_OFFLINE, self.poll_interval),
        };
        if live.failures >= patience {
            let id = device.known.id.clone();
            let before = std::mem::replace(&mut live.presence, Presence::Offline(reason.clone()));
            match before {
                Presence::Offline(known) if known == reason => {}
                Presence::Offline(_) => self.emit(Event::StillOffline { id, reason }),
                Presence::Unknown | Presence::Online => self.emit(Event::Offline { id, reason }),
            }
        }
        pause
    }

    fn take(&self, device: &Device, message: &Message, version: Version) -> Result<bool, Error> {
        let mut live = lock(&device.live);
        live.take_an_answer(&device.known.id, message, version)?;
        let is_a_query = [QUERY, NEW_QUERY].contains(&message.command);
        if is_a_query && message.text.windows(POINTS_ARE_NOT_VALID.len()).any(|part| part == POINTS_ARE_NOT_VALID) {
            if version == Version::V35 || std::mem::replace(&mut live.asks_by_number, true) {
                return Err(Error::NoState);
            }
            live.ask_for_the_state(&device.known.id)?;
            return Ok(false);
        }
        let Some(points) = points_of(&message.text) else { return Ok(false) };
        if let Some(pending) = live.pending.take_if(|pending| pending.see(&points)) {
            let _ = pending.progress.send(Progress::Reported);
        }
        if live.proven.replace(version).is_none() {
            live.failures = 0;
        }
        self.accept(device, &mut live, points);
        Ok(true)
    }

    fn accept(&self, device: &Device, live: &mut Live, points: Fields) {
        let id = || device.known.id.clone();
        live.state.update(points);
        if let Ok(reading) = live.state.reading() {
            if live.problem.take().is_some() {
                self.emit(Event::Solved { id: id() });
            }
            if live.reported.as_ref() != Some(&reading) {
                live.reported = Some(reading.clone());
                self.emit(Event::Reported { id: id(), reading });
            }
        }
        if !matches!(live.presence, Presence::Online) {
            live.presence = Presence::Online;
            self.emit(Event::Online { id: id() });
        }
    }

    fn keep_alive(&self, device: &Device, round: u32) -> Result<(), Error> {
        let mut live = lock(&device.live);
        let id = &device.known.id;
        live.is_steady = true;
        live.send(&request::heartbeat(id))?;
        if round.is_multiple_of(ROUNDS_BETWEEN_QUERIES) {
            live.ask_for_the_state(id)?;
        }
        if let Some(meter) = live.state.meter_points() {
            live.send(&request::refresh(&meter))?;
        }
        if let Err(reason) = live.state.reading()
            && live.problem.as_ref() != Some(&reason)
        {
            live.problem = Some(reason.clone());
            self.emit(Event::Problem { id: id.clone(), reason });
        }
        Ok(())
    }

    fn change(&self, id: &str, change: &Change, given_up: impl Fn() -> bool) -> Result<(), Error> {
        let device = self.devices.get(id).ok_or(Error::UnknownDevice)?;
        let _turn = device.turns.take();
        if given_up() {
            return Err(Error::GivenUp);
        }
        let (progress, version) = {
            let mut live = lock(&device.live);
            if self.is_stopped() {
                return Err(Error::Stopped);
            }
            if let (None, Presence::Offline(reason)) = (&live.writer, &live.presence) {
                return Err(reason.clone());
            }
            let wanted = live.state.request(change)?;
            let version = live.writer.as_ref().ok_or(Error::NotConnected)?.version();
            let request = request::control(id, version, &wanted);
            let sequence = live.send(&request)?;
            let (sender, progress) = channel();
            live.pending = Some(Pending {
                sequence,
                command: request.command,
                wanted,
                seen: Fields::new(),
                is_acknowledged: false,
                progress: sender,
            });
            (progress, version)
        };
        let mut was_acknowledged = false;
        let reason = loop {
            let step = progress.recv_timeout(PATIENCE_FOR_AN_ANSWER).or_else(|_| {
                let mut live = lock(&device.live);
                progress.try_recv().inspect_err(|_| {
                    live.pending = None;
                    if !was_acknowledged {
                        live.hang_up_for(Error::Unanswered);
                    }
                })
            });
            match step {
                Ok(Progress::Reported) => return Ok(()),
                Ok(Progress::Acknowledged) => was_acknowledged = true,
                Ok(Progress::Refused(code)) => return Err(Error::Refused(code)),
                Ok(Progress::Lost(reason)) => break reason,
                Err(_) if was_acknowledged => return Err(Error::NotApplied),
                Err(_) => break Error::Unconfirmed,
            }
        };
        let may_be_the_key = version == Version::V31 && matches!(reason, Error::Closed | Error::Unconfirmed);
        Err(if may_be_the_key { Error::KeyDoubtful } else { reason })
    }
}

fn is_same(seen: &Value, wanted: &Value) -> bool {
    match (seen, wanted) {
        (Value::String(seen), Value::String(wanted)) => seen.eq_ignore_ascii_case(wanted),
        _ => seen == wanted,
    }
}

impl Live {
    fn take_an_answer(&mut self, id: &str, message: &Message, version: Version) -> Result<(), Error> {
        if ![CONTROL, NEW_CONTROL].contains(&message.command) {
            return Ok(());
        }
        let Some(pending) = self.pending.as_mut().filter(|pending| pending.command == message.command) else {
            return Ok(());
        };
        if pending.is_refused_by(message, version) {
            let _ = pending.progress.send(Progress::Refused(message.code));
            self.pending = None;
        } else if message.code == 0 && !std::mem::replace(&mut pending.is_acknowledged, true) {
            let _ = pending.progress.send(Progress::Acknowledged);
            return self.ask_for_the_state(id);
        }
        Ok(())
    }

    fn hang_up_for(&mut self, reason: Error) {
        self.fail_the_command(&reason);
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Both);
            self.closed_for = Some(reason);
        }
    }

    fn fail_the_command(&mut self, reason: &Error) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.progress.send(Progress::Lost(reason.clone()));
        }
    }

    fn version(&self) -> Result<Version, Error> {
        match (&self.announced, self.proven) {
            (_, Some(proven)) if self.failures.is_multiple_of(2) => Ok(proven),
            (Some(announced), _) => Version::parse(announced).ok_or_else(|| Error::UnsupportedVersion(announced.clone())),
            (None, Some(proven)) => Ok(proven),
            (None, None) => Ok(VERSIONS_TO_TRY[self.tried % VERSIONS_TO_TRY.len()]),
        }
    }

    fn send(&mut self, request: &Request) -> Result<u32, Error> {
        if let Some(reason) = &self.closed_for {
            return Err(reason.clone());
        }
        let sent = self.writer.as_mut().ok_or(Error::NotConnected)?.send(request);
        if let Err(reason @ Error::Silent) = &sent {
            self.closed_for = Some(reason.clone());
        }
        sent
    }

    fn ask_for_the_state(&mut self, id: &str) -> Result<(), Error> {
        let version = self.writer.as_ref().ok_or(Error::NotConnected)?.version();
        let request = if self.asks_by_number { request::query_by_number(id) } else { request::query(id, version) };
        self.send(&request).map(drop)
    }
}

fn points_of(text: &[u8]) -> Option<Fields> {
    let Ok(Value::Object(mut message)) = serde_json::from_slice(text) else { return None };
    let holder = match message.remove("data") {
        Some(Value::Object(data)) if !message.contains_key("dps") => data,
        _ => message,
    };
    match holder.get("dps") {
        Some(Value::Object(points)) if !holder.contains_key("cid") => Some(points.clone()),
        _ => None,
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_on_a_connection_that_the_plugin_closed_names_its_reason() {
        let device = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = Link::open(device.local_addr().unwrap()).unwrap();
        let socket = stream.try_clone().ok();
        let link = Link::start(stream, Version::V33, Key([0; 16]), Instant::now()).unwrap();
        let mut live = Live { socket, writer: link.writer().ok(), ..Live::default() };
        assert!(live.send(&request::heartbeat("lamp")).is_ok());

        live.hang_up_for(Error::Unanswered);

        assert_eq!(live.send(&request::heartbeat("lamp")), Err(Error::Unanswered));
    }

    #[test]
    fn a_version_that_worked_comes_before_another_one_that_is_announced() {
        let announced = |version: &str, failures| {
            Live { announced: Some(version.into()), proven: Some(Version::V33), failures, ..Live::default() }.version()
        };

        assert_eq!(announced("3.2", 0), Ok(Version::V33));
        assert_eq!(announced("3.2", 1), Err(Error::UnsupportedVersion("3.2".into())));
        assert_eq!(announced("3.4", 1), Ok(Version::V34));
        assert_eq!(announced("3.2", 2), Ok(Version::V33));
    }

    fn alone(known: KnownDevice) -> (Network, Device, std::sync::mpsc::Receiver<Event>) {
        let (sender, events) = std::sync::mpsc::channel();
        let settings = Settings { devices: Vec::new(), poll_interval: Duration::ZERO, broadcasts: false, port: DEVICE_PORT };
        let network = Network::start(settings, move |event| drop(sender.send(event))).unwrap();
        (network, Device::new(known, DEVICE_PORT), events)
    }

    fn lamp(address: String) -> KnownDevice {
        KnownDevice { id: "lamp".into(), key: Key([0; 16]), address: Some(address), kind: None }
    }

    #[test]
    fn a_device_goes_offline_once_however_often_the_reason_changes() {
        let (network, device, events) = alone(lamp("192.0.2.20".into()));
        let reasons = ["refused", "timed out"].map(|reason| Error::Unreachable(reason.into()));
        for reason in reasons.iter().cycle().take(6) {
            network.inner.part(&device, reason.clone(), false);
        }

        let id = || "lamp".to_owned();
        let [refused, timed_out] = reasons;
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [
                Event::Offline { id: id(), reason: refused.clone() },
                Event::StillOffline { id: id(), reason: timed_out.clone() },
                Event::StillOffline { id: id(), reason: refused },
                Event::StillOffline { id: id(), reason: timed_out },
            ]
        );
    }

    #[test]
    fn a_stopped_network_opens_no_connection_after_a_late_lookup() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let (network, device, _events) = alone(lamp(listener.local_addr().unwrap().to_string()));
        network.stop();

        assert!(network.inner.converse(&device, &mut Lookup::default(), &mut false).is_err());

        assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn a_reason_to_hang_up_does_not_outlive_the_connection_it_was_meant_for() {
        let mut live = Live::default();

        live.hang_up_for(Error::Unanswered);

        assert_eq!(live.closed_for, None);
    }
}
