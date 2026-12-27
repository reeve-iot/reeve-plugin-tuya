mod announcer;
mod crypt;
mod device;
mod wire;

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::Value;

use announcer::Announcer;
use device::Device;
pub use device::{Habit, Model, Options, Received};
use wire::{Inbox, Wire};

pub struct Simulator {
    shared: Arc<Shared>,
    port: u16,
    threads: Vec<JoinHandle<()>>,
}

struct Shared {
    device: Mutex<Device>,
    handled: Condvar,
    line: Mutex<Option<Line>>,
    stopped: AtomicBool,
    holding: Mutex<bool>,
    released: Condvar,
}

struct Line {
    stream: TcpStream,
    wire: Wire,
}

impl Simulator {
    pub fn start(options: Options) -> io::Result<Simulator> {
        let server = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, options.port))?;
        let port = server.local_addr()?.port();
        let announcer = if options.broadcasts { Some(Announcer::open(&options)?) } else { None };
        let shared = Arc::new(Shared {
            device: Mutex::new(Device::new(options)),
            handled: Condvar::new(),
            line: Mutex::default(),
            stopped: AtomicBool::new(false),
            holding: Mutex::new(false),
            released: Condvar::new(),
        });
        let serving = shared.clone();
        let mut threads = vec![std::thread::spawn(move || serving.serve(&server))];
        if let Some(announcer) = announcer {
            let announcing = shared.clone();
            threads.push(std::thread::spawn(move || announcer.run(|| announcing.stopped())));
        }
        Ok(Simulator { shared, port, threads })
    }

    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn point(&self, number: u8) -> Value {
        self.shared.device.lock().unwrap().point(number)
    }

    pub fn state(&self) -> Value {
        self.shared.device.lock().unwrap().state()
    }

    pub fn set(&self, number: u8, value: Value) {
        self.shared.device.lock().unwrap().set(number, value.clone());
        self.shared.tell(number, value);
    }

    pub fn set_silently(&self, number: u8, value: Value) {
        self.shared.device.lock().unwrap().set(number, value);
    }

    pub fn pair_again(&self, key: &str) {
        self.shared.device.lock().unwrap().pair(key);
        self.hang_up();
    }

    pub fn hang_up(&self) {
        if let Some(line) = &*self.shared.line.lock().unwrap() {
            let _ = line.stream.shutdown(Shutdown::Both);
        }
    }

    pub fn send_garbage(&self) {
        if let Some(line) = &mut *self.shared.line.lock().unwrap() {
            let _ = line.stream.write_all(b"garbage");
        }
    }

    pub fn hold_answers(&self) {
        *self.shared.holding.lock().unwrap() = true;
    }

    pub fn release_answers(&self) {
        *self.shared.holding.lock().unwrap() = false;
        self.shared.released.notify_all();
    }

    pub fn received(&self) -> Vec<Received> {
        self.shared.device.lock().unwrap().received()
    }

    pub fn wait_for(&self, patience: Duration, wanted: impl Fn(&Received) -> bool) -> Option<Received> {
        let find = |device: &Device| device.received().into_iter().find(&wanted);
        let device = self.shared.device.lock().unwrap();
        let (device, _) = self.shared.handled.wait_timeout_while(device, patience, |device| find(device).is_none()).unwrap();
        find(&device)
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        self.release_answers();
        self.hang_up();
        let _ = TcpStream::connect(self.address());
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn serve(self: &Arc<Self>, server: &TcpListener) {
        let mut callers: Vec<JoinHandle<()>> = Vec::new();
        for caller in server.incoming() {
            if self.stopped() {
                break;
            }
            let Ok(stream) = caller else { continue };
            let mut line = self.line.lock().unwrap();
            if line.is_some() {
                continue;
            }
            let (Ok(reading), wire) = (stream.try_clone(), self.device.lock().unwrap().wire()) else { continue };
            *line = Some(Line { stream, wire: wire.clone() });
            let talking = self.clone();
            callers.push(std::thread::spawn(move || {
                talking.talk(reading, wire);
                *talking.line.lock().unwrap() = None;
            }));
        }
        for caller in callers {
            let _ = caller.join();
        }
    }

    fn talk(&self, mut stream: TcpStream, mut wire: Wire) {
        let mut inbox = Inbox::default();
        let mut bytes = [0; 1024];
        while let Ok(count @ 1..) = stream.read(&mut bytes) {
            inbox.add(&bytes[..count]);
            while let Some(packet) = inbox.take() {
                let Some(call) = wire.understand(&packet) else { return };
                if call.is_a_command() {
                    self.device.lock().unwrap().note(&call);
                    self.handled.notify_all();
                    let holding = self.holding.lock().unwrap();
                    drop(self.released.wait_while(holding, |holding| *holding).unwrap());
                }
                let replies = self.device.lock().unwrap().answer(&call, &mut wire);
                self.handled.notify_all();
                let mut line = self.line.lock().unwrap();
                let Some(line) = line.as_mut() else { return };
                line.wire = wire.clone();
                for reply in replies {
                    if line.stream.write_all(&reply).is_err() {
                        return;
                    }
                }
            }
        }
    }

    fn tell(&self, number: u8, value: Value) {
        if let Some(line) = &mut *self.line.lock().unwrap() {
            let packet = line.wire.push(number, value);
            let _ = line.stream.write_all(&packet);
        }
    }
}
