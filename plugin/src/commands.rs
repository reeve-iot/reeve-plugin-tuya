use reeve_plugin::records::{ColorValue, DeviceCommand};
use reeve_plugin::{Error, Result, codes};
use tuya_lan::Change;

pub fn change(command: &DeviceCommand) -> Result<Change> {
    let mut change = Change::default();
    for value in &command.values {
        let is_taken = match value.key.as_str() {
            "light.isOn" => set(&mut change.on, value.bool_value),
            "light.brightness" => set(&mut change.brightness, value.number_value.map(|percent| percent.round() as u8)),
            "light.colorTemperature" => set(&mut change.kelvin, value.number_value.map(|kelvin| kelvin.round() as u16)),
            "light.color" => set(&mut change.colour, value.color_value.as_ref().map(hue_and_saturation)),
            key => match (channel(key), value.bool_value) {
                (Some(channel), Some(on)) => {
                    change.channels.insert(channel, on);
                    true
                }
                _ => false,
            },
        };
        if !is_taken {
            let reason = format!("'{}' cannot be set on a Tuya device", value.key);
            return Err(Error::coded(codes::NOT_SUPPORTED, reason));
        }
    }
    Ok(change)
}

fn set<T>(member: &mut Option<T>, value: Option<T>) -> bool {
    *member = value;
    member.is_some()
}

fn channel(key: &str) -> Option<u8> {
    let channels = key.strip_prefix("switch.channels[").or_else(|| key.strip_prefix("outlet.channels["))?;
    channels.strip_suffix("].isOn")?.parse().ok()
}

fn hue_and_saturation(colour: &ColorValue) -> (f64, f64) {
    let [red, green, blue] = [colour.red, colour.green, colour.blue].map(f64::from);
    let most = red.max(green).max(blue);
    let range = most - red.min(green).min(blue);
    if range == 0.0 {
        return (0.0, 0.0);
    }
    let sector = if most == red {
        (green - blue) / range
    } else if most == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    ((sector * 60.0).rem_euclid(360.0), range / most * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_keeps_its_hue_and_saturation_whatever_its_brightness() {
        for (red, green, blue, hue, saturation) in [
            (255, 0, 0, 0.0, 100.0),
            (0, 128, 0, 120.0, 100.0),
            (127, 127, 255, 240.0, 50.2),
            (255, 0, 128, 329.9, 100.0),
            (9, 9, 9, 0.0, 0.0),
        ] {
            let (h, s) = hue_and_saturation(&ColorValue::new(red, green, blue));

            assert!((h - hue).abs() < 0.1 && (s - saturation).abs() < 0.1, "{red} {green} {blue}: {h} {s}");
        }
    }
}
