use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::broadcast::Announcement;
use crate::discovery::{Discovery, PORTS};
use crate::frame::{Message, NEW_QUERY, QUERY, Version};
use crate::key::Key;
use crate::link::{Link, Writer};
use crate::request::{self, Request};
use crate::state::{Change, Kind, Reading, State};
use crate::turns::Turns;
use crate::{Error, Fields};

pub const DEVICE_PORT: u16 = 6668;
pub const MOST_STRANGERS: usize = 64;
const VERSIONS_TO_TRY: [Version; 4] = [Version::V33, Version::V34, Version::V35, Version::V31];
const PATIENCE_FOR_THE_STATE: Duration = Duration::from_secs(5);
const PATIENCE_FOR_AN_ANSWER: Duration = Duration::from_secs(5);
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
    Problem { id: String, reason: Error },
    Solved { id: String },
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
            threads: Mutex::default(),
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
            lock(&device.live).hang_up();
        }
        let threads = std::mem::take(&mut *lock(&self.inner.threads));
        for thread in threads {
            let _ = thread.join();
        }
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
    writer: Option<Writer>,
    pending: Option<Pending>,
}

struct Pending {
    sequence: u32,
    command: u32,
    points: Fields,
    done: Sender<Result<(), Error>>,
}

impl Pending {
    fn is_answered_by(&self, message: &Message, version: Version) -> bool {
        message.command == self.command && (version == Version::V35 || message.sequence == self.sequence)
    }

    fn is_visible_in(&self, points: &Fields) -> bool {
        self.points.iter().all(|(point, wanted)| points.get(point) == Some(wanted))
    }
}

struct Inner {
    devices: BTreeMap<String, Arc<Device>>,
    port: u16,
    strangers: Mutex<HashSet<String>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    deaf: Mutex<HashMap<u16, String>>,
    stopped: Mutex<bool>,
    stopping: Condvar,
    poll_interval: Duration,
    sink: Box<dyn Fn(Event) + Send + Sync>,
}

impl Inner {
    fn emit(&self, event: Event) {
        (self.sink)(event);
    }

    fn spawn(self: &Arc<Self>, work: impl FnOnce(&Inner) + Send + 'static) -> io::Result<()> {
        let inner = self.clone();
        let thread = std::thread::Builder::new().stack_size(STACK_OF_A_THREAD).spawn(move || work(&inner))?;
        lock(&self.threads).push(thread);
        Ok(())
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
        loop {
            let mut knows_the_state = false;
            let Err(reason) = self.converse(device, &mut knows_the_state);
            let reason = if reason == Error::Closed && !knows_the_state { Error::NotAccepted } else { reason };
            if self.is_stopped() || self.stops_within(self.part(device, reason)) {
                return;
            }
        }
    }

    fn converse(&self, device: &Device, knows_the_state: &mut bool) -> Result<Infallible, Error> {
        let (address, version) = {
            let live = lock(&device.live);
            (live.address.clone().ok_or(Error::AddressUnknown)?, live.version()?)
        };
        let stream = Link::open(&address)?;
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

    fn part(&self, device: &Device, reason: Error) -> Duration {
        let mut live = lock(&device.live);
        live.writer = None;
        live.socket = None;
        live.pending = None;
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
        let is_known = matches!(&live.presence, Presence::Offline(known) if *known == reason);
        if live.failures >= patience && !is_known {
            live.presence = Presence::Offline(reason.clone());
            self.emit(Event::Offline { id: device.known.id.clone(), reason });
        }
        pause
    }

    fn take(&self, device: &Device, message: &Message, version: Version) -> Result<bool, Error> {
        let mut live = lock(&device.live);
        if let Some(pending) = live.pending.take_if(|pending| pending.is_answered_by(message, version)) {
            if message.code == 0 {
                self.accept(device, &mut live, pending.points);
                let _ = pending.done.send(Ok(()));
            } else {
                let _ = pending.done.send(Err(Error::Refused(message.code)));
            }
        }
        let is_a_query = [QUERY, NEW_QUERY].contains(&message.command);
        if is_a_query && message.text.windows(POINTS_ARE_NOT_VALID.len()).any(|part| part == POINTS_ARE_NOT_VALID) {
            if version == Version::V35 || std::mem::replace(&mut live.asks_by_number, true) {
                return Err(Error::NoState);
            }
            live.ask_for_the_state(&device.known.id)?;
            return Ok(false);
        }
        let Some(points) = points_of(&message.text) else { return Ok(false) };
        if let Some(pending) = live.pending.take_if(|pending| pending.is_visible_in(&points)) {
            let _ = pending.done.send(Ok(()));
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
        let answer = {
            let mut live = lock(&device.live);
            if let (None, Presence::Offline(reason)) = (&live.writer, &live.presence) {
                return Err(reason.clone());
            }
            let points = live.state.request(change)?;
            let version = live.writer.as_ref().ok_or(Error::NotConnected)?.version();
            let request = request::control(id, version, &points);
            let sequence = live.send(&request)?;
            let (done, answer) = channel();
            live.pending = Some(Pending { sequence, command: request.command, points, done });
            answer
        };
        match answer.recv_timeout(PATIENCE_FOR_AN_ANSWER) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Disconnected) => Err(Error::Closed),
            Err(RecvTimeoutError::Timeout) => {
                lock(&device.live).hang_up();
                Err(Error::Unconfirmed)
            }
        }
    }
}

impl Live {
    fn hang_up(&mut self) {
        self.pending = None;
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    fn version(&self) -> Result<Version, Error> {
        match (&self.announced, self.proven) {
            (Some(announced), _) => Version::parse(announced).ok_or_else(|| Error::UnsupportedVersion(announced.clone())),
            (None, Some(proven)) => Ok(proven),
            (None, None) => Ok(VERSIONS_TO_TRY[self.tried % VERSIONS_TO_TRY.len()]),
        }
    }

    fn send(&mut self, request: &Request) -> Result<u32, Error> {
        self.writer.as_mut().ok_or(Error::NotConnected)?.send(request)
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
