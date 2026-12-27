mod commands;
mod config;
mod devices;
mod reporter;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reeve_plugin::records::{
    ConnectionCommandRequest, ConnectionResourceRequest, HealthReport, InputCommandRequest, PluginHealthStatus,
};
use reeve_plugin::{CallHost, Host, Plugin, PluginType, Result, plugin};
use tuya_lan::{DEVICE_PORT, Network, Settings};

use config::Config;
use reporter::Reporter;

const CONNECTIONS: &str = "devices";

#[cfg(not(test))]
const POLL_INTERVAL: Duration = Duration::from_secs(10);
#[cfg(test)]
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[cfg(not(test))]
const TURN_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(test)]
const TURN_INTERVAL: Duration = Duration::from_millis(50);

struct Tuya {
    host: Host,
    reporter: Arc<Reporter>,
    config: Result<Config, String>,
    phase: Mutex<Phase>,
}

enum Phase {
    Waiting,
    Connected(Arc<Network>),
    Stopped,
}

fn main() -> ExitCode {
    tuya().run()
}

fn tuya() -> PluginType<Tuya> {
    plugin::<Tuya>("tuya")
        .health_get(|tuya, _| Ok(tuya.health()))
        .input_command(|tuya, caller, request| tuya.command(caller, request))
        .input_resync(|tuya, _| tuya.resync())
        .connection_lost(|tuya, _, _| {
            tuya.advance(Phase::Waiting);
            Ok(())
        })
}

impl Plugin for Tuya {
    type Config = BTreeMap<String, String>;

    fn create(host: Host, fields: Self::Config) -> Result<Self> {
        let config = Config::read(&fields);
        let names = config.as_ref().map(|config| config.names.clone()).unwrap_or_default();
        let reporter = Arc::new(Reporter::new(host.clone(), names));
        Ok(Tuya { host, reporter, config, phase: Mutex::new(Phase::Waiting) })
    }

    fn start(self: &Arc<Self>) -> Result<()> {
        if self.config.is_ok() {
            let tuya = self.clone();
            std::thread::Builder::new().spawn(move || tuya.take_turns())?;
        }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        self.advance(Phase::Stopped);
        Ok(())
    }
}

impl Tuya {
    fn take_turns(&self) {
        let connections = ConnectionResourceRequest::new(CONNECTIONS);
        let mut last_failure = None;
        loop {
            let is_connected = match &*lock(&self.phase) {
                Phase::Stopped => return,
                Phase::Waiting => false,
                Phase::Connected(_) => true,
            };
            let turn = self.may_connect(&connections, is_connected).and_then(|may| match (is_connected, may) {
                (false, true) => self.connect().map(Some).inspect_err(|_| drop(self.host.connection_release(&connections))),
                (true, false) => Ok(Some(Phase::Waiting)),
                _ => Ok(None),
            });
            let failure = turn.as_ref().err().map(ToString::to_string);
            if let Some(reason) = failure.as_ref().filter(|_| failure != last_failure && !self.host.is_cancelled()) {
                self.host.warning(format!("The connections to the devices cannot be opened: {reason}"));
            }
            last_failure = failure;
            if let Ok(Some(phase)) = turn {
                self.advance(phase);
            }
            if self.host.wait_cancelled(TURN_INTERVAL) {
                return;
            }
        }
    }

    fn may_connect(&self, connections: &ConnectionResourceRequest, is_connected: bool) -> Result<bool> {
        Ok((!is_connected && self.host.connection_acquire(connections)?.held) || self.host.connection_is_owned(connections)?.held)
    }

    fn connect(&self) -> Result<Phase> {
        self.reporter.forget_troubles();
        let devices = self.config.as_ref().map(|config| config.devices.clone()).unwrap_or_default();
        let settings = Settings { devices, poll_interval: POLL_INTERVAL, broadcasts: true, port: DEVICE_PORT };
        let reporter = self.reporter.clone();
        Ok(Phase::Connected(Arc::new(Network::start(settings, move |event| reporter.take(event))?)))
    }

    fn advance(&self, next: Phase) {
        let left = {
            let mut phase = lock(&self.phase);
            if matches!(*phase, Phase::Stopped) { next } else { std::mem::replace(&mut *phase, next) }
        };
        if let Phase::Connected(network) = left {
            network.stop();
        }
    }

    fn command(&self, caller: &CallHost, request: InputCommandRequest) -> Result<()> {
        let change = commands::change(&request.command)?;
        match self.network() {
            Some(network) => Ok(network.change(&request.source_id, &change, || caller.is_cancelled())?),
            None => {
                let request = ConnectionCommandRequest::new(CONNECTIONS, request.source_id).with_command(request.command);
                self.host.connection_command(&request)
            }
        }
    }

    fn network(&self) -> Option<Arc<Network>> {
        match &*lock(&self.phase) {
            Phase::Connected(network) => Some(network.clone()),
            _ => None,
        }
    }

    fn resync(&self) -> Result<()> {
        match self.network() {
            Some(network) => {
                self.reporter.forget_descriptions();
                network.repeat_reports();
                Ok(())
            }
            None => self.host.connection_resync(&ConnectionResourceRequest::new(CONNECTIONS)),
        }
    }

    fn health(&self) -> HealthReport {
        let config = match &self.config {
            Ok(config) => config,
            Err(reason) => return HealthReport::new(PluginHealthStatus::NotConfigured).with_message(reason),
        };
        let Some(network) = self.network() else {
            let message = "Waiting for the connections to the devices, which only one replica of Reeve opens.";
            return HealthReport::new(PluginHealthStatus::Healthy).with_message(message);
        };
        let relies_on_broadcasts = config.devices.is_empty() || config.devices.iter().any(|device| device.address.is_none());
        let deaf = network.deaf().filter(|_| relies_on_broadcasts);
        self.reporter.health(&config.devices, &network.devices_without_state(), deaf)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
