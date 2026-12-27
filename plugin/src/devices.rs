use std::collections::BTreeSet;

use reeve_plugin::records::*;
use tuya_lan::{Light, Reading, Tone};

const WARMEST: f64 = 2000.0;
const COLDEST: f64 = 6500.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Relays { channels: BTreeSet<u8>, measures: bool },
    Light { dims: bool, tunes: bool, colours: bool },
}

impl Shape {
    pub fn of(reading: &Reading) -> Shape {
        match reading {
            Reading::Relays { channels, meter } => {
                Shape::Relays { channels: channels.keys().copied().collect(), measures: meter.is_some() }
            }
            Reading::Light(light) => Shape::Light { dims: light.dims, tunes: light.tunes, colours: light.colours },
        }
    }
}

pub fn describe(id: &str, name: &str, shape: &Shape) -> TypedDiscoveredDevice {
    match shape {
        Shape::Relays { channels, measures: false } => DiscoveredSwitchDevice::new(describe_channels(channels), id, name).into(),
        Shape::Relays { channels, measures: true } => {
            let mut outlet = DiscoveredOutletDevice::new(describe_channels(channels), id, name);
            outlet.power_watts = Some(measurement("power", "Power", "W"));
            outlet.voltage_volts = Some(measurement("voltage", "Voltage", "V"));
            outlet.current_amperes = Some(measurement("current", "Current", "A"));
            outlet.into()
        }
        Shape::Light { dims, tunes, colours } => {
            let mut light = DiscoveredLightDevice::new(DiscoveredToggleFeature::new("state", "State", true), id, name);
            light.brightness = dims.then(|| setting("brightness", "Brightness", "%", 1.0, 100.0));
            light.color_temperature = tunes.then(|| setting("colorTemperature", "Color temperature", "K", WARMEST, COLDEST));
            light.color = colours.then(|| DiscoveredColorFeature::new("red", "green", "blue", "Color", true));
            light.into()
        }
    }
}

pub fn state(id: &str, name: &str, reading: &Reading) -> DeviceStateRequest {
    let state: CanonicalDevice = match reading {
        Reading::Relays { channels, meter: None } => {
            let channels = channels.iter().map(|(channel, on)| SwitchChannel::new(i32::from(*channel), *on));
            SwitchDevice::new(channels, id, name, true).into()
        }
        Reading::Relays { channels, meter: Some(meter) } => {
            let channels = channels.iter().map(|(channel, on)| OutletChannel::new(i32::from(*channel), *on));
            let mut power = PowerSpec::new();
            power.power = Some(meter.power);
            power.voltage = Some(meter.voltage);
            power.current = Some(meter.current);
            OutletDevice::new(channels, id, name, true).with_power(power).into()
        }
        Reading::Light(light) => light_state(id, name, light).into(),
    };
    DeviceStateRequest::new(id).with_state(state)
}

fn light_state(id: &str, name: &str, light: &Light) -> LightDevice {
    let mut state = LightDevice::new(light.on, id, name, true);
    state.brightness = light.brightness.map(i32::from);
    match light.tone {
        Tone::White { kelvin } => state.color_temperature = kelvin.map(i32::from),
        Tone::Colour { hue, saturation } => state.color = Some(colour(hue, saturation)),
        Tone::Effect => {}
    }
    state
}

fn colour(hue: f64, saturation: f64) -> ColorValue {
    let [red, green, blue] = [5.0, 3.0, 1.0].map(|offset| {
        let position = (offset + hue / 60.0) % 6.0;
        let missing = position.min(4.0 - position).clamp(0.0, 1.0) * saturation / 100.0;
        ((1.0 - missing) * 255.0).round() as u8
    });
    let mut colour = ColorValue::new(red, green, blue);
    colour.model = Some(ColorModel::HueSaturation);
    colour.hue = Some(hue);
    colour.saturation = Some(saturation);
    colour
}

fn describe_channels(channels: &BTreeSet<u8>) -> Vec<DiscoveredSwitchChannel> {
    let name = |channel: u8| if channels.len() == 1 { "Switch".to_owned() } else { format!("Channel {}", channel + 1) };
    channels
        .iter()
        .map(|channel| DiscoveredSwitchChannel::new((*channel).into(), name(*channel), format!("switch_{channel}"), true))
        .collect()
}

fn measurement(key: &str, name: &str, unit: &str) -> DiscoveredNumericFeature {
    DiscoveredNumericFeature::new(key, name, false).with_unit(unit)
}

fn setting(key: &str, name: &str, unit: &str, least: f64, most: f64) -> DiscoveredNumericFeature {
    DiscoveredNumericFeature::new(key, name, true).with_min_value(least).with_max_value(most).with_step(1.0).with_unit(unit)
}
