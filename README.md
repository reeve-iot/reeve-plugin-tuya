# Reeve Tuya

A [Reeve](https://github.com/reeve-iot/reeve) plugin for Tuya Wi-Fi plugs, switches and lights, which are sold under
many brands and used with the Tuya Smart or Smart Life app. It controls them directly over your home network, without
the Tuya cloud.

Documentation and the product overview: [reeve-iot.dev](https://reeve-iot.dev).

A device keeps its firmware and stays in its app. Changes made at the button or in the app show up in Reeve as well.
Each device needs its **local key**, which you enter by hand; see [local
keys](docs/operations/README.md#local-keys).

## Supported devices

The plugin recognises a device by the data points it reports, not by its model. It has been tested against simulators
and with recorded values, **not yet with real devices**.

| Devices | In Reeve | Type in the configuration |
|---|---|---|
| Plugs that measure, with data points 18 to 20 | outlet with power, voltage and current | not needed |
| Older plugs that measure, with data points 4 to 6 | outlet with power, voltage and current | `switch` |
| Plugs, wall switches, relays and power strips without a meter, up to eight channels | switch | `switch` |
| Bulbs and strips, with data points 20 to 24, or 1 to 5 with a mode | light with brightness, colour temperature and colour, as far as the device has them | not needed |
| Dimmers, and lights without a mode in data points 1 to 4 | light with brightness, and colour temperature where data point 4 has it | `light` |

The versions 3.1, 3.3, 3.4 and 3.5 of the protocol are supported. They were checked against
tinytuya and tuyamock, independent implementations of the protocol. With 3.1, tuyamock 0.0.6 has to announce its version: it
ends with an error when the plugin tries 3.4 first.

Not supported:

- Covers, thermostats, fans, heaters, humidifiers, sensors, cameras and everything else. A ceiling fan with a light
  appears as its light only.
- Devices with battery: they sleep and take no local connection.
- Zigbee and Bluetooth devices, also behind a Tuya gateway.
- Circuit breakers that switch with data point 16, and devices with version 3.2 of the protocol.
- Scenes, music mode, timers, and the energy counter: plugs report it in steps and not as a total.

Many devices accept only **one local connection** at a time. Such a device cannot be used by Reeve and by another local
program, such as Home Assistant with LocalTuya, at the same time.

## Requirements

- A Reeve host with Reeve SDK 1.16.0 support, on x86-64 or arm64.
- The devices and Reeve on the same network. When broadcasts do not reach Reeve, as behind a VLAN or in Kubernetes, the
  plugin needs the address of each device.
- The device id and the local key of each device.

## Installation

Install **Tuya** from the plugin marketplace in Reeve, then add an instance under Integrations. One instance serves all
devices. To add the repository by hand, use the OCI reference `ghcr.io/reeve-iot/reeve-plugin-tuya`.

Enter a line with the id and the key of each device in the field **Device keys**. An instance without any configuration
lists in its health the ids of the devices it hears. When the health asks for the type of a device, enter it in the
field **Devices**. See [Configuration](docs/operations/README.md#configuration).

## Trying it without a device

With Rust installed through `rustup`:

```bash
cargo run -p tuya-simulator -- --model bulb
```

This plays a bulb with the id `bf00000000000simulator` and the key `0123456789abcdef`, which an instance of the plugin
on the same network finds once it has that key.

## Documentation

- [Operations](docs/operations/README.md): local keys, configuration, networks without broadcasts, health, upgrades.
- [FAQ](docs/faq.md): known problems and common questions.
- [Architecture](docs/architecture/README.md): how the plugin and the protocol work.
- [Contributing](CONTRIBUTING.md): building, testing and releasing.

## Licence

MIT, see [LICENSE](LICENSE). The released artifact carries the notices of the third-party packages it contains, see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Tuya is a trademark of its owner; this project is not affiliated with
Tuya.
