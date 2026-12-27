use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use reeve_plugin::records::{DeviceAvailabilityRequest, DeviceDiscoveredRequest, HealthReport, PluginHealthStatus};
use reeve_plugin::{Host, Result};
use tuya_lan::{Error, Event, KnownDevice, Reading};

use crate::devices::{self, Shape};
use crate::lock;

pub struct Reporter {
    host: Host,
    names: BTreeMap<String, String>,
    devices: Mutex<BTreeMap<String, Device>>,
    strangers: Mutex<BTreeSet<String>>,
}

#[derive(Default)]
struct Device {
    described: Option<Shape>,
    offline: Option<Error>,
    told: Vec<Error>,
    problem: Option<Error>,
    report_refused: bool,
    availability_refused: bool,
}

impl Device {
    fn is_news(&mut self, reason: &Error) -> bool {
        let is_news = !self.told.contains(reason);
        if is_news {
            self.told.push(reason.clone());
        }
        is_news
    }
}

impl Reporter {
    pub fn new(host: Host, names: BTreeMap<String, String>) -> Reporter {
        Reporter { host, names, devices: Mutex::default(), strangers: Mutex::default() }
    }

    pub fn take(&self, event: Event) {
        match event {
            Event::Reported { id, reading } => {
                let refused = !self.deliver(&id, |reporter| reporter.report(&id, &reading));
                self.update(&id, |device| {
                    device.report_refused = refused;
                    device.availability_refused &= refused;
                });
            }
            Event::Online { id } => {
                self.update(&id, |device| device.offline = None);
                self.deliver_availability(&id, true);
            }
            Event::Offline { id, reason } => {
                self.host.warning(format!("{}: {reason}.", self.label(&id)));
                self.update(&id, |device| {
                    device.told = vec![reason.clone()];
                    device.offline = Some(reason);
                });
                self.deliver_availability(&id, false);
            }
            Event::StillOffline { id, reason } => {
                if self.update(&id, |device| device.is_news(&reason)) {
                    self.host.warning(format!("{}: {reason}.", self.label(&id)));
                }
                self.update(&id, |device| device.offline = Some(reason));
            }
            Event::Problem { id, reason } => {
                self.host.warning(format!("{}: {reason}.", self.label(&id)));
                self.update(&id, |device| device.problem = Some(reason));
            }
            Event::Solved { id } => self.update(&id, |device| device.problem = None),
            Event::Lost { id, reason } => {
                self.host.info(format!("{}: the connection is opened again: {reason}.", self.label(&id)))
            }
            Event::Stranger { id } => {
                self.host.info(format!("The device {id} is left out: it has no local key in the configuration."));
                lock(&self.strangers).insert(id);
            }
        }
    }

    pub fn forget_troubles(&self) {
        lock(&self.devices).values_mut().for_each(|device| (device.offline, device.problem) = (None, None));
    }

    pub fn forget_descriptions(&self) {
        lock(&self.devices).values_mut().for_each(|device| device.described = None);
    }

    pub fn health(&self, configured: &[KnownDevice], without_state: &[String], deaf: Option<String>) -> HealthReport {
        let devices = lock(&self.devices);
        let mut by_reason: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for KnownDevice { id, .. } in configured {
            let known = devices.get(id);
            let reason = match known.and_then(|device| device.offline.as_ref().or(device.problem.as_ref())) {
                Some(reason) => reason.to_string(),
                None if without_state.contains(id) => "no state yet".to_owned(),
                None if known.is_some_and(|device| device.report_refused || device.availability_refused) => {
                    "Reeve did not take the last report".to_owned()
                }
                None => continue,
            };
            by_reason.entry(reason).or_default().push(self.label(id));
        }
        let mut troubles = Vec::new();
        troubles.extend((!by_reason.is_empty()).then(|| not_ready(configured.len(), &by_reason)));
        troubles.extend(deaf.map(|reason| format!("Announcements of the devices cannot be received on {reason}.")));
        if !troubles.is_empty() {
            return HealthReport::new(PluginHealthStatus::Degraded).with_message(troubles.join(" "));
        }

        let mut message = match configured.len() {
            0 => "No devices yet.".to_owned(),
            1 => "1 device.".to_owned(),
            count => format!("{count} devices."),
        };
        let strangers = lock(&self.strangers);
        if !strangers.is_empty() {
            let strangers: Vec<&str> = strangers.iter().map(String::as_str).collect();
            message += &format!(" Devices without a local key: {}.", strangers.join(", "));
        }
        HealthReport::new(PluginHealthStatus::Healthy).with_message(message)
    }

    fn report(&self, id: &str, reading: &Reading) -> Result<()> {
        let name = self.name(id);
        let shape = Shape::of(reading);
        if self.update(id, |device| device.described.as_ref() != Some(&shape)) {
            self.host.device_discovered(&DeviceDiscoveredRequest::new(devices::describe(id, &name, &shape)))?;
            self.update(id, |device| device.described = Some(shape));
        }
        self.host.device_state(&devices::state(id, &name, reading))
    }

    fn available(&self, id: &str, online: bool) -> Result<()> {
        self.host.device_availability(&DeviceAvailabilityRequest::new(id, online))
    }

    fn deliver_availability(&self, id: &str, online: bool) {
        let refused = !self.deliver(id, |reporter| reporter.available(id, online));
        self.update(id, |device| device.availability_refused = refused);
    }

    fn deliver(&self, id: &str, report: impl FnOnce(&Reporter) -> Result<()>) -> bool {
        let outcome = report(self);
        if let Err(error) = &outcome
            && !self.host.is_cancelled()
        {
            self.host.warning(format!("{}: Reeve did not take a report: {error}", self.label(id)));
        }
        outcome.is_ok()
    }

    fn update<T>(&self, id: &str, change: impl FnOnce(&mut Device) -> T) -> T {
        change(lock(&self.devices).entry(id.to_owned()).or_default())
    }

    fn name(&self, id: &str) -> String {
        self.names.get(id).cloned().unwrap_or_else(|| format!("Tuya {id}"))
    }

    fn label(&self, id: &str) -> String {
        self.names.get(id).map_or_else(|| id.to_owned(), |name| format!("{name} ({id})"))
    }
}

fn not_ready(known: usize, by_reason: &BTreeMap<String, Vec<String>>) -> String {
    let count: usize = by_reason.values().map(Vec::len).sum();
    let mut message = format!("Devices not ready: {count} of {known}.");
    for (reason, labels) in by_reason {
        message += &format!(" {}: {reason}.", labels.join(", "));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_told_once_while_a_device_is_offline() {
        let mut device = Device::default();
        let told = [Error::KeyWrong, Error::NoState, Error::KeyWrong, Error::NoState].map(|reason| device.is_news(&reason));

        assert_eq!(told, [true, true, false, false]);
    }

    #[test]
    fn counts_the_devices_that_are_not_ready_and_joins_those_with_the_same_reason() {
        let by_reason = BTreeMap::from([
            ("the key is wrong".to_owned(), vec!["Desk".to_owned()]),
            ("no answer".to_owned(), vec!["Lamp".to_owned(), "Pump".to_owned()]),
        ]);

        assert_eq!(not_ready(9, &by_reason), "Devices not ready: 3 of 9. Lamp, Pump: no answer. Desk: the key is wrong.");
    }
}
