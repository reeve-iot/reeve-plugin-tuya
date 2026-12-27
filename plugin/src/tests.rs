use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use reeve_plugin::harness::{Harness, Instance};
use reeve_plugin::records::ConnectionHeldResponse;
use reeve_plugin::{Error, Result};
use serde_json::{Value, json};
use tuya_simulator::{Habit, Model, Options, Simulator};

use crate::tuya;

const KEY: &str = "k'3y,<w>i|t}h$;+";
const PATIENCE: Duration = Duration::from_secs(10);

fn plugin() -> Harness {
    plugin_that_may_connect(Arc::new(AtomicBool::new(true)))
}

fn plugin_that_may_connect(may: Arc<AtomicBool>) -> Harness {
    let harness = Harness::new(tuya());
    for operation in ["connection.acquire", "connection.is_owned"] {
        let may = may.clone();
        harness.answer(operation, move |_: Value| Ok(ConnectionHeldResponse::new(may.load(Ordering::SeqCst))));
    }
    harness
}

fn simulate(model: Model) -> (String, Simulator) {
    simulate_with(model, |_| {})
}

fn simulate_with(model: Model, adjust: impl FnOnce(&mut Options)) -> (String, Simulator) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let id = format!("bf00000plugin{:09}", std::process::id() * 100 + NEXT.fetch_add(1, Ordering::Relaxed));
    let mut options = Options {
        model,
        id: id.clone(),
        key: KEY.into(),
        version: "3.4".into(),
        port: 0,
        broadcasts: false,
        habit: Habit::Usual,
    };
    adjust(&mut options);
    (id, Simulator::start(options).unwrap())
}

fn configured(id: &str, simulator: &Simulator, kind: &str) -> Value {
    json!({"devices": format!("{id}, Desk, {}, {kind}", simulator.address()), "deviceKeys": format!("{id}, {KEY}")})
}

fn wait(harness: &Harness, operation: &str, wanted: impl Fn(&Value) -> bool) -> Value {
    let mut count = 1;
    loop {
        let asked = harness.wait_asked::<Value>(operation, count);
        count = asked.len() + 1;
        if let Some(found) = asked.into_iter().find(&wanted) {
            return found;
        }
    }
}

fn description(harness: &Harness) -> Value {
    wait(harness, "device.discovered", |_| true)["device"].clone()
}

fn state(harness: &Harness, wanted: impl Fn(&Value) -> bool) -> Value {
    wait(harness, "device.state", |request| wanted(&request["state"]))["state"].clone()
}

fn command(instance: &Instance, source: &str, kind: &str, values: Value) -> Result<()> {
    instance.call("input.command", &json!({"sourceId": source, "command": {"deviceType": kind, "values": values}}))
}

fn toggle(key: &str, on: bool) -> Value {
    json!([{"key": key, "kind": "Toggle", "boolValue": on}])
}

fn health(instance: &Instance) -> (String, String) {
    let report: Value = instance.call("health.get", &()).unwrap();
    let text = |name: &str| report[name].as_str().unwrap_or_default().to_owned();
    (text("status"), text("message"))
}

fn wait_health(instance: &Instance, wanted: impl Fn(&str, &str) -> bool) -> String {
    let start = Instant::now();
    loop {
        let (status, message) = health(instance);
        if wanted(&status, &message) {
            return message;
        }
        assert!(start.elapsed() < PATIENCE, "{status}: {message}");
        std::thread::yield_now();
    }
}

#[test]
fn a_switch_is_described_reported_and_switched() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();

    let device = description(&harness);
    assert_eq!((&device["deviceKind"], &device["friendlyName"]), (&json!("switch"), &json!("Desk")));
    assert_eq!(state(&harness, |_| true)["channels"], json!([{"index": 0, "isOn": false}]));

    command(&instance, &id, "Switch", toggle("switch.channels[0].isOn", true)).unwrap();

    assert_eq!(simulator.point(1), true);
    state(&harness, |state| state["channels"][0]["isOn"] == true);
    assert_eq!(health(&instance), ("Healthy".into(), "1 device.".into()));
    instance.stop().unwrap();
}

#[test]
fn a_plug_that_measures_is_an_outlet_in_canonical_units() {
    let (id, simulator) = simulate(Model::Plug);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, ""));
    instance.start().unwrap();

    let device = description(&harness);
    assert_eq!((&device["deviceKind"], &device["powerWatts"]["unit"]), (&json!("outlet"), &json!("W")));
    let state = state(&harness, |_| true);
    assert_eq!((&state["power"]["power"], &state["power"]["voltage"]), (&json!(54.2), &json!(224.0)));
    assert_eq!(state["power"]["current"], 0.304);

    command(&instance, &id, "Outlet", toggle("outlet.channels[0].isOn", true)).unwrap();
    assert_eq!(simulator.point(1), true);
    instance.stop().unwrap();
}

#[test]
fn a_bulb_is_a_light_with_white_and_colours() {
    let (id, simulator) = simulate(Model::Bulb);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, ""));
    instance.start().unwrap();

    let device = description(&harness);
    assert_eq!(device["deviceKind"], "light");
    assert_eq!((&device["colorTemperature"]["minValue"], &device["brightness"]["maxValue"]), (&json!(2000.0), &json!(100.0)));
    assert_eq!(device["color"]["isControllable"], true);
    let first = state(&harness, |_| true);
    assert_eq!((&first["brightness"], &first["colorTemperature"], &first["color"]), (&json!(50), &json!(3059), &Value::Null));

    let warm = json!([
        {"key": "light.isOn", "kind": "Toggle", "boolValue": true},
        {"key": "light.brightness", "kind": "Number", "numberValue": 20.0},
        {"key": "light.colorTemperature", "kind": "Number", "numberValue": 2000.0}
    ]);
    command(&instance, &id, "Light", warm).unwrap();
    state(&harness, |state| state["isOn"] == true && state["brightness"] == 20 && state["colorTemperature"] == 2000);

    let green = json!([{"key": "light.color", "kind": "Color", "colorValue": {"red": 0, "green": 255, "blue": 0}}]);
    command(&instance, &id, "Light", green).unwrap();
    assert_eq!(simulator.point(24), "007803e800c8");
    let coloured = state(&harness, |state| state["color"]["hue"] == 120.0 && state["brightness"] == 20);
    assert_eq!((&coloured["color"]["green"], &coloured["color"]["red"]), (&json!(255), &json!(0)));
    assert_eq!(coloured["colorTemperature"], Value::Null);
    instance.stop().unwrap();
}

#[test]
fn a_device_without_an_address_is_found_and_a_stranger_named_in_the_health() {
    let (id, _device) = simulate_with(Model::Plug, |options| (options.broadcasts, options.port) = (true, 6668));
    let (stranger, _stranger) = simulate_with(Model::Plug, |options| options.broadcasts = true);
    let harness = plugin();
    let instance = harness.create(json!({"deviceKeys": format!("{id}, {KEY}")}));
    instance.start().unwrap();

    assert_eq!(description(&harness)["friendlyName"], format!("Tuya {id}"));
    wait_health(&instance, |status, message| {
        status == "Healthy" && message.contains("without a local key") && message.contains(&stranger) && !message.contains(&id)
    });
    instance.stop().unwrap();
}

#[test]
fn a_device_that_goes_away_is_offline_and_comes_back() {
    let (id, simulator) = simulate(Model::Switch);
    let configuration = configured(&id, &simulator, "switch");
    let port = simulator.port();
    let harness = plugin();
    let instance = harness.create(configuration);
    instance.start().unwrap();
    state(&harness, |_| true);

    drop(simulator);
    wait(&harness, "device.availability", |request| request["sourceId"] == *id && request["online"] == false);
    wait_health(&instance, |status, message| {
        status == "Degraded" && message.contains(&format!("Desk ({id})")) && message.contains("cannot be reached")
    });

    let again = Options {
        model: Model::Switch,
        id: id.clone(),
        key: KEY.into(),
        version: "3.4".into(),
        port,
        broadcasts: false,
        habit: Habit::Usual,
    };
    let _simulator = Simulator::start(again).unwrap();
    wait_health(&instance, |status, _| status == "Healthy");
    assert_eq!(harness.asked::<Value>("device.availability").last().unwrap()["online"], true);
    instance.stop().unwrap();
}

#[test]
fn a_device_of_unknown_type_and_one_with_a_wrong_key_say_what_to_do() {
    let (heater, simulator) = simulate(Model::Heater);
    let harness = plugin();
    let instance = harness.create(configured(&heater, &simulator, ""));
    instance.start().unwrap();
    wait_health(&instance, |status, message| status == "Degraded" && message.contains("enter its type, switch or light"));
    instance.stop().unwrap();

    let (id, simulator) = simulate_with(Model::Switch, |options| options.key = "another-key-0001".into());
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    let message = wait_health(&instance, |status, message| status == "Degraded" && message.contains("the local key is wrong"));
    assert!(!message.contains(KEY), "{message}");
    assert!(harness.log().iter().all(|(_, line)| !line.contains(KEY)));
    instance.stop().unwrap();
}

#[test]
fn a_wrong_configuration_says_so_and_connects_to_nothing() {
    let harness = plugin();
    let instance = harness.create(json!({"devices": "Desk lamp"}));
    instance.start().unwrap();

    assert_eq!(health(&instance).0, "NotConfigured");
    instance.stop().unwrap();
    assert!(harness.asked::<Value>("connection.acquire").is_empty());
}

#[test]
fn a_command_that_cannot_be_carried_out_fails_with_the_reason() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    state(&harness, |_| true);

    let mode = json!([{"key": "climate.mode", "kind": "Enum", "tokenValue": "heat"}]);
    assert_eq!(command(&instance, &id, "Climate", mode).unwrap_err().code(), Some("NOT_SUPPORTED"));
    let third = toggle("switch.channels[2].isOn", true);
    assert_eq!(command(&instance, &id, "Switch", third).unwrap_err().message(), "the device has no channel 3");
    let on = toggle("switch.channels[0].isOn", true);
    assert_eq!(command(&instance, "unknown", "Switch", on).unwrap_err().message(), "the device is not known");
    assert_eq!(simulator.received(), []);
    instance.stop().unwrap();
}

#[test]
fn a_command_whose_caller_gave_up_is_not_carried_out_later() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    state(&harness, |_| true);
    let switch =
        |on: bool| json!({"sourceId": id, "command": {"deviceType": "Switch", "values": toggle("switch.channels[0].isOn", on)}});

    simulator.hold_answers();
    let first = instance.begin::<_, ()>("input.command", &switch(true));
    simulator.wait_for(PATIENCE, |_| true).unwrap();
    let second = instance.begin::<_, ()>("input.command", &switch(false));
    second.cancel();
    simulator.release_answers();

    first.wait().unwrap();
    assert!(second.wait().is_err());
    instance.stop().unwrap();
    assert_eq!(simulator.received().len(), 1);
    assert_eq!(simulator.point(1), true);
}

#[test]
fn a_resync_describes_and_reports_everything_again() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    wait(&harness, "device.availability", |request| request["online"] == true);

    instance.call::<_, ()>("input.resync", &()).unwrap();

    assert_eq!(harness.asked::<Value>("device.discovered").len(), 2);
    instance.stop().unwrap();
}

#[test]
fn an_instance_that_holds_the_connections_already_opens_them() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    harness.answer("connection.acquire", |_: Value| Ok(ConnectionHeldResponse::new(false)));
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();

    state(&harness, |_| true);
    instance.stop().unwrap();
}

#[test]
fn a_report_that_reeve_refuses_shows_in_the_health() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    harness.answer("device.discovered", |_: Value| Err::<Value, _>(Error::new("no room")));
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();

    wait_health(&instance, |status, message| status == "Degraded" && message.contains("Reeve did not take"));
    harness.answer("device.discovered", |_: Value| Ok(json!({})));
    simulator.set(1, json!(true));
    wait_health(&instance, |status, _| status == "Healthy");
    instance.stop().unwrap();
}

#[test]
fn a_refused_availability_is_settled_by_the_next_state_reeve_takes() {
    let (id, simulator) = simulate(Model::Switch);
    let harness = plugin();
    harness.answer("device.availability", |_: Value| Err::<Value, _>(Error::new("no room")));
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    wait_health(&instance, |status, message| status == "Degraded" && message.contains("Reeve did not take"));

    simulator.set(1, json!(true));

    wait_health(&instance, |status, _| status == "Healthy");
    instance.stop().unwrap();
}

#[test]
fn a_replica_without_the_connections_hands_commands_over_until_its_turn_comes() {
    let (id, simulator) = simulate(Model::Switch);
    let may = Arc::new(AtomicBool::new(false));
    let harness = plugin_that_may_connect(may.clone());
    let instance = harness.create(configured(&id, &simulator, "switch"));
    instance.start().unwrap();
    harness.wait_asked::<Value>("connection.acquire", 2);

    command(&instance, &id, "Switch", toggle("switch.channels[0].isOn", true)).unwrap();
    instance.call::<_, ()>("input.resync", &()).unwrap();
    let handed = harness.asked::<Value>("connection.command");
    assert_eq!((&handed[0]["sourceId"], &handed[0]["command"]["values"][0]["boolValue"]), (&json!(id), &json!(true)));
    assert_eq!(harness.asked::<Value>("connection.resync").len(), 1);
    assert!(health(&instance).1.contains("only one replica"));
    assert_eq!(simulator.received(), []);

    may.store(true, Ordering::SeqCst);
    state(&harness, |_| true);

    may.store(false, Ordering::SeqCst);
    instance.call::<_, ()>("connection.lost", &json!({"resourceId": "devices"})).unwrap();
    assert!(health(&instance).1.contains("only one replica"));
    instance.stop().unwrap();
}
