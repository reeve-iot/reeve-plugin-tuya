# Operations

## Requirements

- A Reeve host with Reeve SDK 1.16.0 support, on x86-64 or arm64. Reeve refuses to install a release whose
  `minSdkVersion` is above its own SDK version.
- Access to `ghcr.io`, from which the backend pulls the plugin.
- The devices reachable from the process that runs the plugin, on TCP port 6668. To find them by itself, the plugin
  also needs their broadcasts on the UDP ports 6666, 6667 and 7000; see [When announcements do not reach
  Reeve](#when-announcements-do-not-reach-reeve).

## Installation

Install **Tuya** from the plugin marketplace in Reeve, then add an instance under Integrations. One instance serves all
devices.

Each release publishes the plugin as the OCI artifact `ghcr.io/reeve-iot/reeve-plugin-tuya:<version>`, signed with the
Reeve publisher key (signer label `reeve`), which Reeve trusts out of the box. It holds the program for `linux-x64` and
`linux-arm64`, each with its third-party notices.

The plugin asks for no permissions. It opens its own connections to the devices, which are not subject to the host's
outbound HTTP host list. It never connects to the internet.

## Local keys

Every device has a local key of 16 characters. Tuya gives it to the device when it is paired, so **a device that is
paired again has a new key**. The app does not show it. Ways to get it:

- A tool you already use. Software that controls the device locally stores its id and its key.
- A project of your own on Tuya's developer platform. Its device query returns the key as `local_key`, see [Tuya's
  documentation](https://developer.tuya.com/en/docs/cloud/device-management?id=K9g6rfntdz78a). tinytuya describes [the
  steps](https://github.com/jasonacox/tinytuya#setup-wizard---getting-local-keys) and reads the keys of all your
  devices. Tuya offers a trial edition [for individual developers and for
  debugging](https://developer.tuya.com/en/docs/iot/membership-service?id=K9m8k45jwvg9j), prohibits its commercial use
  and limits the number of calls and devices. According to tinytuya it ends after a month and can be extended. Read
  Tuya's terms of use before you sign up; this project has not reviewed them. The keys stay valid when the trial ends.

The plugin contains no client for the Tuya cloud and cannot fetch a key.

## Configuration

| Key | Type | Required | Default | Meaning |
|---|---|---|---|---|
| `devices` | LargeText | no | | One device per line: `id, name, address, type`. Only the id is required. |
| `deviceKeys` | LargeText, secret | no | | One key per line: `id, key`. |

```text
bf0123456789abcdefghij, Desk lamp
bf0123456789abcdefghik, Pump, 192.0.2.20
bf0123456789abcdefghil, , , switch
```

- `id`: the device id, 10 to 32 letters and digits. The app calls it the virtual ID.
- `name`: the first name of the device in Reeve. Without one it is `Tuya <id>`. A name cannot contain a comma.
- `address`: an IPv4 address or a host name (an address is the safer choice, because a slow name server holds up the
  connection), with `:port` when the device does not use 6668. With an address, the
  plugin always uses it and ignores where the device announces itself.
- `type`: `switch` or `light`. Plugs that measure and most bulbs are recognised without it. The plugin does not guess
  about other devices, because a heater or a garage door reports the same data points as a switch.

Every device in `devices` needs a key in `deviceKeys`. A device that has only a key works as well. A key can contain a
comma.

Reeve shows `deviceKeys` masked, so enter all keys again when you change the field. A wrong line makes the instance
NotConfigured with a message that names the field and the line; a message never contains a key.

## When announcements do not reach Reeve

The devices announce their id, address and protocol version by UDP broadcast, which does not pass a router, a VLAN or
the network of a container. Run the plugin on the devices' network, such as the host network of a container. When that
is not possible, enter the `address` of every device and give the devices fixed addresses in your router.

The plugin then finds the version of the protocol by trying one after the other, which takes up to half a minute.
Nothing else is lost: a device reports its changes over the connection.

## Devices and capabilities

The device's `sourceId` is its Tuya device id.

| In Reeve | Fields | Commands |
|---|---|---|
| Switch | one channel per relay; channel 0 is data point 1 | each channel on and off |
| Outlet | channels, `power` (W), `voltage` (V), `current` (A) | each channel on and off |
| Light | on and off, `brightness` (1–100 %), `colorTemperature` (2000–6500 K), `color` | all of them |

- A light shows either its colour temperature or its colour, whichever is active. While it runs a scene it shows neither
  and no brightness; a new brightness, temperature or colour ends the scene.
- The devices do not tell the range of their colour temperature. The plugin assumes 2000 to 6500 K, as the Tuya
  integration of Home Assistant does, whose readings it is tested against. tuya-local assumes 2700 to 6500 K for most
  lights. The values are approximate.
- Voltage and power are read as tenths, or as hundredths when the voltage would otherwise be above 500 V.
- The USB sockets of a power strip are often data point 7, which is channel 6.

- A command succeeds when the device reports the new values. When a device acknowledges a command but keeps other values, such
  as a brightness it limits, the command fails and Reeve shows what the device reports.
- A command that switches a light off and sets its brightness, temperature or colour only switches it off.

## Health

| State | When |
|---|---|
| NotConfigured | a line of the configuration is wrong |
| Healthy | every configured device answers; the message counts them and lists devices heard on the network that have no key. Also a replica that waits because another one holds the connections |
| Degraded | a device is offline, does not accept the connection, needs a type, or has not reported a state; Reeve refused the last report of a device; or broadcasts cannot be received although a device relies on them. The message starts with how many devices are not ready and names them under each reason |

What each message means is in the [FAQ](../faq.md).

## Replicas

Because many devices accept only one connection, one replica of the backend holds the connections to all devices. The
others hand commands over to it. When it goes away, another one takes over.

## Upgrades

Install the newer version from the marketplace. The plugin stores nothing of its own: the configuration is in Reeve,
and the devices report their state again after the start. A release that needs a newer host says so in the
[changelog](../../CHANGELOG.md); update Reeve first.
