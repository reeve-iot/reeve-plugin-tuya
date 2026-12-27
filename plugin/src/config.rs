use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use tuya_lan::{Key, Kind, KnownDevice, Range, is_device_id};

const DEVICES: &str = "devices";
const DEVICE_KEYS: &str = "deviceKeys";
const MASK: &str = "***";

#[derive(Debug, Default)]
pub struct Config {
    pub devices: Vec<KnownDevice>,
    pub names: BTreeMap<String, String>,
}

impl Config {
    pub fn read(fields: &BTreeMap<String, String>) -> Result<Config, String> {
        let mut keys = BTreeMap::new();
        for line in lines(fields, DEVICE_KEYS) {
            let (id, key) = line.key()?;
            let device = KnownDevice { id: id.clone(), key, address: None, kind: None };
            if keys.insert(id, device).is_some() {
                return Err(line.refuse("this device has two keys"));
            }
        }
        let mut devices = BTreeMap::new();
        let mut names = BTreeMap::new();
        for line in lines(fields, DEVICES) {
            let details = line.details()?;
            if devices.contains_key(&details.id) {
                return Err(line.refuse(format!("the device {} is listed twice", details.id)));
            }
            let Some(device) = keys.remove(&details.id) else {
                return Err(line.refuse(format!("the device {} has no key in {DEVICE_KEYS}", details.id)));
            };
            devices.insert(details.id.clone(), KnownDevice { address: details.address, kind: details.kind, ..device });
            names.extend(details.name.map(|name| (details.id, name)));
        }
        devices.extend(keys);
        Ok(Config { devices: devices.into_values().collect(), names })
    }
}

struct Details {
    id: String,
    name: Option<String>,
    address: Option<String>,
    kind: Option<Kind>,
}

struct Line<'a> {
    field: &'static str,
    number: usize,
    text: &'a str,
}

fn lines<'a>(fields: &'a BTreeMap<String, String>, field: &'static str) -> impl Iterator<Item = Line<'a>> {
    let text = fields.get(field).map_or("", String::as_str);
    let lines = text.lines().enumerate().filter(|(_, line)| !line.trim().is_empty());
    lines.map(move |(index, line)| Line { field, number: index + 1, text: line.trim() })
}

impl Line<'_> {
    fn refuse(&self, reason: impl std::fmt::Display) -> String {
        format!("{}, line {}: {reason}.", self.field, self.number)
    }

    fn id(&self, text: &str) -> Result<String, String> {
        if is_device_id(text) {
            Ok(text.to_owned())
        } else {
            Err(self.refuse("it must start with the device id, for example bf0123456789abcdefghij"))
        }
    }

    fn details(&self) -> Result<Details, String> {
        let parts: Vec<&str> = self.text.split(',').map(str::trim).collect();
        let part = |index: usize| parts.get(index).copied().filter(|part| !part.is_empty());
        let id = self.id(parts[0])?;
        if parts.len() > 4 {
            return Err(self.refuse("write a device as id, name, address, type; a name cannot contain a comma"));
        }
        let address = part(2);
        if let Some(address) = address
            && !is_address(address)
        {
            return Err(self.refuse(format!("'{address}' is not an address such as 192.0.2.20 or 192.0.2.20:6668")));
        }
        let kind = match part(3) {
            None => None,
            Some("switch") => Some(Kind::Switch),
            Some("light") => Some(Kind::Light(None)),
            Some("light 255") => Some(Kind::Light(Some(Range::To255))),
            Some("light 1000") => Some(Kind::Light(Some(Range::To1000))),
            Some(other) => {
                return Err(self.refuse(format!("the type must be switch, light, light 255 or light 1000, not '{other}'")));
            }
        };
        Ok(Details { id, name: part(1).map(str::to_owned), address: address.map(str::to_owned), kind })
    }

    fn key(&self) -> Result<(String, Key), String> {
        if self.text == MASK {
            return Err(
                self.refuse("*** only stands for the keys saved before, which are gone now; enter the keys of all devices")
            );
        }
        let (id, key) = self.text.split_once(',').ok_or_else(|| self.refuse("write a key as id, key"))?;
        let id = self.id(id.trim())?;
        let key = Key::parse(key.trim()).ok_or_else(|| self.refuse("a local key has exactly 16 characters"))?;
        Ok((id, key))
    }
}

fn is_address(address: &str) -> bool {
    let (host, port) = address.split_once(':').map_or((address, None), |(host, port)| (host, Some(port)));
    let last = host.rsplit('.').next().unwrap_or(host);
    let looks_like_a_number = last.to_ascii_lowercase().starts_with("0x") || last.chars().all(|c| c.is_ascii_digit());
    let host_is_valid = if looks_like_a_number {
        host.parse::<Ipv4Addr>().is_ok_and(|ip| !ip.is_multicast() && !ip.is_broadcast() && !ip.is_unspecified())
    } else {
        host.split('.').all(is_label)
    };
    host_is_valid && port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port != 0))
}

fn is_label(label: &str) -> bool {
    let is_framed = label.starts_with('-') || label.ends_with('-');
    !label.is_empty() && !is_framed && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "bf0123456789abcdefghij";
    const OTHER: &str = "01234567890123456789";
    const KEY: &str = "k'3y,<w>i|t}h$;+";

    fn read(devices: &str, keys: &str) -> Result<Config, String> {
        Config::read(&BTreeMap::from([(DEVICES.to_owned(), devices.to_owned()), (DEVICE_KEYS.to_owned(), keys.to_owned())]))
    }

    fn refusal(devices: &str, keys: &str) -> String {
        read(devices, keys).map(drop).expect_err("the configuration is refused")
    }

    #[test]
    fn needs_no_field_at_all() {
        assert!(Config::read(&BTreeMap::new()).unwrap().devices.is_empty());
    }

    #[test]
    fn joins_a_device_with_its_key_even_when_the_key_has_a_comma() {
        let config = read(&format!("\n{ID}, Desk lamp, 192.0.2.20, light\r\n"), &format!("{ID}, {KEY}\n{OTHER},{KEY}")).unwrap();

        let [only_a_key, full] = &config.devices[..] else { panic!("two devices, not {:?}", config.devices) };
        assert_eq!((full.id.as_str(), full.key, full.kind), (ID, Key::parse(KEY).unwrap(), Some(Kind::Light(None))));
        assert_eq!(full.address.as_deref(), Some("192.0.2.20"));
        assert_eq!((only_a_key.id.as_str(), &only_a_key.address, only_a_key.kind), (OTHER, &None, None));
        assert_eq!(config.names, BTreeMap::from([(ID.to_owned(), "Desk lamp".to_owned())]));
    }

    #[test]
    fn a_light_can_name_the_range_of_its_brightness() {
        for (text, range) in [("light 255", Range::To255), ("light 1000", Range::To1000)] {
            let config = read(&format!("{ID}, , , {text}"), &format!("{ID}, {KEY}")).unwrap();

            assert_eq!(config.devices[0].kind, Some(Kind::Light(Some(range))));
        }
    }

    #[test]
    fn names_the_field_and_the_line_it_refuses() {
        let keys = format!("{ID}, {KEY}");
        assert!(refusal("Desk lamp", &keys).starts_with("devices, line 1: it must start with the device id"));
        assert!(refusal(&format!("{ID}\n\n{ID}"), &keys).starts_with("devices, line 3: the device"));
        assert!(refusal(&format!("{ID}, a, b, light, 2"), &keys).contains("a name cannot contain a comma"));
        assert!(
            refusal(&format!("{ID}, , , plug"), &keys).contains("must be switch, light, light 255 or light 1000, not 'plug'")
        );
        assert!(refusal(&format!("{ID}, , http://192.0.2.20"), &keys).contains("is not an address"));
        assert!(refusal(OTHER, &keys).contains("has no key in deviceKeys"));
        assert!(refusal("", ID).starts_with("deviceKeys, line 1: write a key as id, key"));
        assert!(refusal("", &format!("{keys}\n{keys}")).contains("two keys"));
        assert!(refusal("", "***\n").contains("*** only stands for the keys saved before"));
    }

    #[test]
    fn refuses_an_address_no_device_can_have() {
        for address in [
            "0x7f.0.0.1",
            "0x7f000001",
            "0X7f000001",
            "224.0.0.1",
            "239.1.2.3",
            "255.255.255.255",
            "0.0.0.0",
            "-",
            "a..b",
            "-a.b",
            "127.1",
        ] {
            let refusal = refusal(&format!("{ID}, , {address}"), &format!("{ID}, {KEY}"));
            assert!(refusal.contains(&format!("'{address}' is not an address")), "{refusal}");
        }
        for address in ["192.0.2.20:6669", "plug.example", "desk-lamp", "plug7"] {
            read(&format!("{ID}, , {address}"), &format!("{ID}, {KEY}")).unwrap();
        }
    }

    #[test]
    fn never_shows_a_key() {
        let refusal = refusal("", &format!("{ID}, {KEY}too long"));
        assert!(refusal.contains("exactly 16 characters") && !refusal.contains("k'3y"), "{refusal}");

        let config = format!("{:?}", read("", &format!("{ID}, {KEY}")).unwrap());
        assert!(!config.contains("k'3y"), "{config}");
    }
}
