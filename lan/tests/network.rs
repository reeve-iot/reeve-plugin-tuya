use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::{Value, json};
use tuya_lan::{Change, Error, Event, Key, Kind, KnownDevice, Light, Meter, Network, Reading, Settings, Tone};
use tuya_simulator::{Habit, Model, Options, Simulator};

const KEY: &str = "k'3y,<w>i|t}h$;+";
const PATIENCE: Duration = Duration::from_secs(20);
const VERSIONS: [&str; 4] = ["3.1", "3.3", "3.4", "3.5"];

fn device(model: Model, version: &str) -> Options {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = std::process::id() * 100 + NEXT.fetch_add(1, Ordering::Relaxed);
    Options {
        model,
        id: format!("bf00000000lan{number:09}"),
        key: KEY.into(),
        version: version.into(),
        port: 0,
        broadcasts: false,
        habit: Habit::Usual,
    }
}

fn known(options: &Options, simulator: &Simulator, kind: Option<Kind>) -> KnownDevice {
    KnownDevice { id: options.id.clone(), key: Key::parse(KEY).unwrap(), address: Some(simulator.address()), kind }
}

fn found(options: &Options, simulator: &Simulator) -> Settings {
    let device = KnownDevice { address: None, ..known(options, simulator, Some(Kind::Switch)) };
    Settings { devices: vec![device], poll_interval: Duration::from_millis(100), broadcasts: true, port: simulator.port() }
}

fn settings(device: KnownDevice) -> Settings {
    Settings { devices: vec![device], poll_interval: Duration::from_millis(100), broadcasts: false, port: 6668 }
}

struct Listener {
    network: Network,
    events: Mutex<Receiver<Event>>,
}

impl Listener {
    fn start(device: KnownDevice) -> Listener {
        Listener::with(settings(device))
    }

    fn with(settings: Settings) -> Listener {
        let (sender, events) = channel();
        let network = Network::start(settings, move |event| drop(sender.send(event))).unwrap();
        Listener { network, events: Mutex::new(events) }
    }

    fn wait<T>(&self, what: &str, mut wanted: impl FnMut(Event) -> Option<T>) -> T {
        let events = self.events.lock().unwrap();
        loop {
            let event = events.recv_timeout(PATIENCE).unwrap_or_else(|_| panic!("no event: {what}"));
            if let Some(found) = wanted(event) {
                return found;
            }
        }
    }

    fn reading(&self, fits: impl Fn(&Reading) -> bool) -> Reading {
        self.wait("a report", |event| match event {
            Event::Reported { reading, .. } if fits(&reading) => Some(reading),
            _ => None,
        })
    }

    fn channels(&self, wanted: &[(u8, bool)]) {
        let wanted = BTreeMap::from_iter(wanted.iter().copied());
        self.reading(|reading| matches!(reading, Reading::Relays { channels, .. } if *channels == wanted));
    }

    fn light(&self, fits: impl Fn(&Light) -> bool) -> Light {
        match self.reading(|reading| matches!(reading, Reading::Light(light) if fits(light))) {
            Reading::Light(light) => light,
            Reading::Relays { .. } => unreachable!(),
        }
    }

    fn expect_no_other_reading(&self) {
        self.network.repeat_reports();
        let mut readings = Vec::new();
        while let Ok(event) = self.events.lock().unwrap().try_recv() {
            readings.extend(match event {
                Event::Reported { reading, .. } => Some(reading),
                _ => None,
            });
        }
        readings.dedup();
        assert_eq!(readings.len(), 1, "{readings:?}");
    }

    fn wait_for_the_connection(&self, simulator: &Simulator) {
        simulator.set(1, json!(true));
        self.channels(&[(0, true)]);
    }

    fn offline(&self) -> Error {
        self.wait("an offline device", |event| match event {
            Event::Offline { reason, .. } => Some(reason),
            _ => None,
        })
    }

    fn change(&self, options: &Options, change: Change) -> Result<(), Error> {
        self.network.change(&options.id, &change, || false)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.network.stop();
    }
}

fn for_each_version(versions: &[&str], test: impl Fn(&str) + Sync) {
    std::thread::scope(|threads| {
        for version in versions {
            threads.spawn(|| test(version));
        }
    });
}

fn turn(channel: u8, on: bool) -> Change {
    Change { channels: BTreeMap::from([(channel, on)]), ..Change::default() }
}

#[test]
fn a_switch_of_every_version_is_found_out_read_and_switched() {
    for version in VERSIONS {
        let options = device(Model::Switch, version);
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));

        listener.channels(&[(0, false)]);
        listener.change(&options, turn(0, true)).unwrap();
        assert_eq!(simulator.point(1), true, "{version}");
        listener.channels(&[(0, true)]);

        simulator.set(1, json!(false));
        listener.channels(&[(0, false)]);
    }
}

#[test]
fn a_strip_switches_only_the_named_channel() {
    let options = device(Model::Strip, "3.3");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false), (1, false), (2, false), (6, false)]);

    listener.change(&options, turn(6, true)).unwrap();

    listener.channels(&[(0, false), (1, false), (2, false), (6, true)]);
    assert_eq!(simulator.received()[0].points, BTreeMap::from([(7, json!(true))]));
    assert_eq!(listener.change(&options, turn(4, true)), Err(Error::ChannelUnknown(4)));
}

#[test]
fn a_plug_measures_and_is_asked_for_fresh_values() {
    let options = device(Model::Plug, "3.4");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, None));

    let first = listener.reading(|_| true);
    let meter = Some(Meter { power: 54.2, voltage: 224.0, current: 0.304 });
    assert_eq!(first, Reading::Relays { channels: BTreeMap::from([(0, false)]), meter });

    simulator.set_silently(19, json!(5935));
    listener.reading(|reading| matches!(reading, Reading::Relays { meter: Some(meter), .. } if meter.power == 593.5));
}

#[test]
fn a_light_takes_brightness_temperature_and_colour() {
    for version in VERSIONS {
        for (model, points) in [(Model::Bulb, [20, 21, 22, 23, 24]), (Model::OldBulb, [1, 2, 3, 4, 5])] {
            let [switch, mode, white, warmth, colour] = points;
            let options = device(model, version);
            let simulator = Simulator::start(options.clone()).unwrap();
            let listener = Listener::start(known(&options, &simulator, None));
            let light = listener.light(|_| true);
            assert!(!light.on && light.dims && light.tunes && light.colours);

            listener
                .change(&options, Change { on: Some(true), brightness: Some(40), kelvin: Some(6500), ..Change::default() })
                .unwrap();
            assert_eq!(simulator.point(switch), true);
            assert_eq!(simulator.point(white), if model == Model::Bulb { 406 } else { 117 });
            assert_eq!(simulator.point(warmth), if model == Model::Bulb { 1000 } else { 255 });
            listener.light(|light| light.brightness == Some(40) && light.tone == Tone::White { kelvin: Some(6500) });

            listener.change(&options, Change { colour: Some((240.0, 100.0)), ..Change::default() }).unwrap();
            assert_eq!(simulator.point(mode), "colour");
            assert_eq!(simulator.point(colour), if model == Model::Bulb { "00f003e80190" } else { "00006600f0ff66" });
            let blue = Tone::Colour { hue: 240.0, saturation: 100.0 };
            listener.light(|light| light.brightness == Some(40) && light.tone == blue);

            simulator.set(mode, json!("scene"));
            listener.light(|light| light.tone == Tone::Effect && light.brightness.is_none());
        }
    }
}

#[test]
fn a_device_that_does_not_say_what_it_is_waits_for_the_type() {
    let options = device(Model::Dimmer, "3.3");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, None));

    let problem = listener.wait("a problem", |event| match event {
        Event::Problem { reason, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(problem, Error::KindUnknown("1, 2, 3, 4".into()));
    drop(listener);

    let listener = Listener::start(known(&options, &simulator, Some(Kind::Light(None))));
    assert_eq!(listener.light(|_| true).brightness, Some(50));
}

#[test]
fn a_device_that_answers_only_named_data_points_is_asked_for_them() {
    for version in ["3.3", "3.4"] {
        let options = Options { habit: Habit::WantsNumbers, ..device(Model::Bulb, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, None));

        assert!(listener.light(|_| true).colours);
    }
}

#[test]
fn a_command_is_confirmed_by_the_report_when_the_device_sends_no_answer() {
    let options = Options { habit: Habit::ReportsWithoutAnswering, ..device(Model::Switch, "3.3") };
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false)]);

    assert_eq!(listener.change(&options, turn(0, true)), Ok(()));
}

#[test]
fn a_command_that_the_device_refuses_or_ignores_fails() {
    for (habit, reason) in [(Habit::RefusesCommands, Error::Refused(1)), (Habit::IgnoresCommands, Error::Unconfirmed)] {
        let options = Options { habit, ..device(Model::Switch, "3.5") };
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
        listener.channels(&[(0, false)]);

        assert_eq!(listener.change(&options, turn(0, true)), Err(reason));
        assert_eq!(simulator.point(1), false);
    }
}

#[test]
fn a_command_that_is_acknowledged_but_not_carried_out_changes_nothing() {
    for_each_version(&VERSIONS, |version| {
        let options = Options { habit: Habit::AcknowledgesOnly, ..device(Model::Switch, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
        listener.channels(&[(0, false)]);

        assert_eq!(listener.change(&options, turn(0, true)), Err(Error::NotApplied), "{version}");
        assert_eq!(listener.change(&options, turn(0, false)), Ok(()), "{version}");
        listener.expect_no_other_reading();
    });
}

#[test]
fn a_brightness_that_the_device_limits_is_reported_as_the_device_has_it() {
    for_each_version(&VERSIONS, |version| {
        let options = Options { habit: Habit::LimitsBrightness, ..device(Model::Bulb, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, None));
        listener.light(|light| light.brightness == Some(50));

        let half = Change { brightness: Some(80), ..Change::default() };
        assert_eq!(listener.change(&options, half), Err(Error::NotApplied), "{version}");
        listener.light(|light| light.brightness == Some(9));
        listener.expect_no_other_reading();
    });
}

#[test]
fn an_acknowledgement_without_the_sequence_of_the_command_still_leads_to_the_state() {
    for_each_version(&["3.3", "3.4"], |version| {
        let options = Options { habit: Habit::AnswersWithSequenceZero, ..device(Model::Switch, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let rarely =
            Settings { poll_interval: Duration::from_secs(3600), ..settings(known(&options, &simulator, Some(Kind::Switch))) };
        let listener = Listener::with(rarely);
        listener.channels(&[(0, false)]);

        assert_eq!(listener.change(&options, turn(0, true)), Ok(()), "{version}");
        listener.channels(&[(0, true)]);
        assert_eq!(listener.change(&options, turn(0, true)), Ok(()), "{version}");
    });
}

#[test]
fn a_late_and_repeated_acknowledgement_does_not_confirm_the_next_command() {
    for_each_version(&["3.3", "3.4", "3.5"], |version| {
        let options = Options { habit: Habit::AcknowledgesLate, ..device(Model::Switch, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
        listener.channels(&[(0, false)]);

        assert_eq!(listener.change(&options, turn(0, true)), Ok(()), "{version}");
        listener.channels(&[(0, true)]);
        let refused = listener.change(&options, turn(0, false)).unwrap_err();
        assert!(matches!(refused, Error::Refused(1) | Error::NotApplied), "{version}: {refused:?}");
        assert_eq!(simulator.point(1), true);
        listener.expect_no_other_reading();
    });
}

#[test]
fn a_command_that_version_3_1_leaves_open_points_to_the_key() {
    let options = device(Model::Switch, "3.1");
    let simulator = Simulator::start(options.clone()).unwrap();
    let wrong = KnownDevice { key: Key::parse("another-key-0001").unwrap(), ..known(&options, &simulator, Some(Kind::Switch)) };
    let listener = Listener::start(wrong);
    listener.channels(&[(0, false)]);

    assert_eq!(listener.change(&options, turn(0, true)), Err(Error::KeyDoubtful));
}

#[test]
fn a_lost_connection_says_who_closed_it() {
    let lost = |listener: &Listener| {
        listener.wait("a lost connection", |event| match event {
            Event::Lost { reason, .. } => Some(reason.to_string()),
            _ => None,
        })
    };
    let options = Options { habit: Habit::IgnoresCommands, ..device(Model::Switch, "3.4") };
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false)]);

    simulator.hang_up();
    let reason = lost(&listener);
    assert!(reason.starts_with("the device closed the connection"), "{reason}");
    listener.wait_for_the_connection(&simulator);

    assert_eq!(listener.change(&options, turn(0, false)), Err(Error::Unconfirmed));
    let reason = lost(&listener);
    assert!(reason.starts_with("the plugin closed the connection"), "{reason}");
    assert!(reason.contains("did not answer a command"), "{reason}");
}

#[test]
fn a_waiting_command_fails_with_the_reason_the_connection_ended_for() {
    type Close = fn(&Listener, &Simulator);
    let closers: [(&str, Close); 3] = [
        ("the plugin closed the connection, because the device sent a message that is damaged", |_, simulator| {
            simulator.send_garbage()
        }),
        ("the plugin closed its connections", |listener, _| listener.network.stop()),
        ("the device closed the connection", |_, simulator| simulator.hang_up()),
    ];
    for (expected, close) in closers {
        let options = device(Model::Switch, "3.3");
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
        listener.channels(&[(0, false)]);

        simulator.hold_answers();
        let reason = std::thread::scope(|threads| {
            let command = threads.spawn(|| listener.change(&options, turn(0, true)));
            simulator.wait_for(PATIENCE, |_| true).unwrap();
            close(&listener, &simulator);
            let reason = command.join().unwrap().unwrap_err().to_string();
            simulator.release_answers();
            reason
        });
        assert!(reason.starts_with(expected), "{expected}: {reason}");
    }
}

#[test]
fn a_damaged_frame_is_named_when_the_connection_is_dropped_for_it() {
    let options = device(Model::Switch, "3.3");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false)]);

    simulator.send_garbage();

    let reason = listener.wait("a lost connection", |event| match event {
        Event::Lost { reason, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(reason, Error::Unreadable);
}

#[test]
fn a_lost_connection_fails_the_command_and_is_opened_again() {
    let options = device(Model::Switch, "3.4");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false)]);

    simulator.hold_answers();
    std::thread::scope(|threads| {
        let command = threads.spawn(|| listener.change(&options, turn(0, true)));
        simulator.wait_for(PATIENCE, |_| true).unwrap();
        simulator.hang_up();
        assert_eq!(command.join().unwrap(), Err(Error::Closed));
        simulator.release_answers();
    });

    simulator.set(1, json!(true));
    listener.channels(&[(0, true)]);
}

#[test]
fn a_key_that_changed_is_named_and_the_device_is_offline() {
    for version in ["3.4", "3.5"] {
        let options = device(Model::Switch, version);
        let simulator = Simulator::start(options.clone()).unwrap();
        let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
        listener.channels(&[(0, false)]);

        simulator.pair_again("another-key-0001");

        assert_eq!(listener.offline(), Error::NotAccepted, "{version}");
        assert_eq!(listener.change(&options, turn(0, true)), Err(Error::NotAccepted));
    }
}

#[test]
fn a_device_that_hides_its_state_is_offline_with_the_reason() {
    let options = Options { habit: Habit::HidesItsState, broadcasts: true, ..device(Model::Switch, "3.3") };
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::with(found(&options, &simulator));

    assert_eq!(listener.offline(), Error::NoState);
    assert_eq!(listener.network.devices_without_state(), [options.id]);
}

#[test]
fn a_device_held_by_another_program_is_offline_until_it_is_free() {
    let options = device(Model::Switch, "3.3");
    let simulator = Simulator::start(options.clone()).unwrap();
    let other = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    other.channels(&[(0, false)]);

    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    assert_eq!(listener.offline(), Error::NotAccepted);

    drop(other);
    listener.channels(&[(0, false)]);
}

#[test]
fn a_device_is_found_by_its_announcement_and_a_stranger_is_named_once() {
    for version in VERSIONS {
        let options = Options { broadcasts: true, ..device(Model::Switch, version) };
        let stranger = Options { broadcasts: true, ..device(Model::Switch, version) };
        let simulator = Simulator::start(options.clone()).unwrap();
        let _stranger = Simulator::start(stranger.clone()).unwrap();
        let listener = Listener::with(found(&options, &simulator));

        let (mut read, mut met) = (0, 0);
        listener.wait("a found device and a stranger", |event| {
            match event {
                Event::Reported { .. } => read += 1,
                Event::Stranger { id } if id == stranger.id => met += 1,
                Event::Stranger { id } => assert_ne!(id, options.id),
                _ => {}
            }
            (read > 0 && met > 0).then_some(())
        });
        assert_eq!(met, 1, "{version}");
        assert_eq!(listener.network.deaf(), None);
    }
}

#[test]
fn a_device_of_an_unsupported_version_is_offline_with_the_reason() {
    let options = Options { broadcasts: true, ..device(Model::Switch, "3.2") };
    let simulator = Simulator::start(options.clone()).unwrap();

    assert_eq!(Listener::with(found(&options, &simulator)).offline(), Error::UnsupportedVersion("3.2".into()));
}

#[test]
fn a_device_with_an_address_that_changes_its_version_is_connected_again() {
    let options = device(Model::Switch, "3.3");
    let before = Simulator::start(options.clone()).unwrap();
    let port = before.port();
    let listener = Listener::with(Settings { broadcasts: true, ..settings(known(&options, &before, Some(Kind::Switch))) });
    listener.channels(&[(0, false)]);
    drop(before);

    let after = Simulator::start(Options { version: "3.4".into(), broadcasts: true, port, ..options }).unwrap();
    after.set(1, json!(true));

    listener.channels(&[(0, true)]);
}

#[test]
fn a_command_whose_caller_gave_up_is_not_sent() {
    let options = device(Model::Switch, "3.3");
    let simulator = Simulator::start(options.clone()).unwrap();
    let listener = Listener::start(known(&options, &simulator, Some(Kind::Switch)));
    listener.channels(&[(0, false)]);

    assert_eq!(listener.network.change(&options.id, &turn(0, true), || true), Err(Error::GivenUp));
    assert_eq!(listener.network.change("bf000000000000000000", &turn(0, true), || false), Err(Error::UnknownDevice));
    assert_eq!(simulator.received(), []);
    assert_eq!(simulator.point(1), Value::Bool(false));
}
