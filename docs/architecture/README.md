# Architecture

The plugin turns Tuya Wi-Fi devices on the local network into ordinary Reeve devices. Supported devices are in the
[README](../../README.md#supported-devices), configuration and health in [Operations](../operations/README.md).

## Structure

The plugin is a native program written in Rust with the
[`reeve-plugin`](https://github.com/reeve-iot/reeve-sdk) crate. Its artifact holds one executable for `linux-x64` and
one for `linux-arm64`, and Reeve runs it in a process of its own. The Cargo workspace has three packages:

| Package | Role |
|---|---|
| `plugin` | the executable `tuya`: configuration, device descriptions and states, commands, health |
| `lan` | the local protocol: discovery, encryption, connections, and the meaning of the data points. It knows nothing about Reeve |
| `simulator` | a device for the tests, also a program to try the plugin without hardware. It has its own implementation of the protocol, so that a misreading in one of the two shows as a failed test |

It links the host's library `libreeve.so.1`, which Reeve puts beside the program and which the artifact does not
contain.

`lan` implements the protocol itself rather than using the crate `rustuya`: that needs an async runtime, confirms only
that a command was queued, and hands on the raw bytes of a message that it cannot decrypt.

## Connection model

Exactly one replica connects to the devices. An instance asks the host for the connection
named `devices` every 5 seconds until it gets it, and gives up its connections when the host says that it lost it.
Without it, the instance forwards commands and resyncs to the holder.

One thread per device keeps a TCP connection open and reads what the device sends. It sends a heartbeat every 10 seconds,
asks a metering plug for fresh values just as often, and asks for the whole state once a minute. Three threads listen for
announcements, one per UDP port. The plugin asks for announcements after 1, 2, 4 seconds and so on, then once a minute.

Commands to one device wait in a line and are served in the order in which they came. A command whose caller has given up
by the time its turn comes is not sent. A command succeeds only when the device reports the wanted
values; the state in Reeve never comes from a command. After an acknowledgement the plugin asks for the state and waits 5
seconds for the values. In the versions 3.1 to 3.4 a refusal counts only with the sequence number of the command.

## Protocol

| Version | Frame | Encryption | Key |
|---|---|---|---|
| 3.1 | `55AA`, CRC-32 | AES-128-ECB for commands, none for the state | local key |
| 3.3 | `55AA`, CRC-32 | AES-128-ECB | local key |
| 3.4 | `55AA`, HMAC-SHA256 | AES-128-ECB | negotiated for each connection |
| 3.5 | `6699` | AES-128-GCM | negotiated for each connection |

The version comes from the announcement. Without one, the plugin tries 3.3, 3.4, 3.5 and 3.1 and keeps the one that
works. A version that has worked comes first: another one that is announced later is tried only after a failed attempt, and
then both in turn.

Announcements arrive as plain JSON on UDP port 6666 (3.1) and encrypted with a key that is the same for all devices on
6667. Devices with 3.5 also answer a question sent to port 7000. The address of a device is the one its announcement was
sent from, never the one named inside.

Some devices with 3.3 or 3.4 answer the question for their state with `data unvalid`. They are asked again for data points
by number: 1 to 9 and 18 to 25.

## Data points

The local protocol has numbers and values. The layouts come from the definitions of
tuya-local and from recordings of Home Assistant:

| Layout | Recognised by | Data points |
|---|---|---|
| Light | 20 is on or off, and 21 names a light mode, or there is no 21 and 22 is a number | 20 switch, 21 mode, 22 brightness, 23 temperature, 24 colour |
| Older light | 1 is on or off, 2 names a light mode | 1 to 5 in the same order |
| Metering plug | 1 is on or off, 18, 19 and 20 are numbers | 1 to 8 channels, 18 mA, 19 power, 20 voltage |
| Anything else | the type in the configuration | |

The brightness runs from 10 to 1000 in data points 22 and 2, and from 25 to 255 in data point 3, or from 10 to 1000 there
when the colour format or a value above 255 shows it. The types `light 255` and `light 1000` replace this choice.
The colour temperature runs from 0 to the upper end of the same range.

The type is asked for because in the definitions of tuya-local a rule that takes any device with an on/off data
point 1 for a switch also matches humidifiers, vacuum cleaners and a garage door opener.

For a few plugs the Tuya cloud declares whole volts and watts for values that are tenths, and Home Assistant shows
2357 V. The plugin reads 235.7 V, which also agrees with the current and the power.

## Failure handling

| Event | Behaviour |
|---|---|
| No connection three times in a row, 10 seconds apart | device offline, Degraded; online again with the next answer |
| The name server does not answer within 15 seconds | counts as no connection; the lookup goes on, and the next attempt waits for its answer. The device is offline after about a minute |
| The reason changes while a device is offline | the health shows the latest one; each reason is written to the log once until the device is online again |
| No announcement for 30 seconds and no address | the same |
| A key that does not fit | offline at once when the device proves it, otherwise after three attempts, or after each version was tried once |
| The connection breaks | a line in the log that says whether the device or the plugin closed it, and why; opened again after a second, or after 10 when it lasted less than 10 seconds; a command that waits for its answer fails with the same reason, except that one nobody answers has a message of its own, and that version 3.1 points to the key. Health stays Healthy until the third failure |
| The connection breaks within 10 seconds, three times in a row | offline until the next answer |
| No message for three rounds of 10 seconds | the plugin closes the connection and opens it again |
| Data points that fit no layout, or not the type | Degraded with the data points; the device does not appear |
| A damaged frame | the plugin closes the connection and opens it again; a frame that the key does not open is skipped once the key has proved right |
| The instance stops during a connection attempt | the attempt is left to end by itself after at most a second of waiting; it reports nothing any more |
| A UDP port cannot be opened | tried again after 1 second, up to once a minute; Degraded when a device relies on it |
| More than 64 devices without a key | the others are not listed |
| A command is acknowledged but not carried out | it fails after 5 seconds; the state stays what the device reports |
| A command is not answered within 5 seconds | it fails, and the plugin closes the connection and opens it again, so that a late answer cannot confirm the next command |
| A command fails | the caller gets the reason; the command is not repeated |
| Reeve does not take a report | a line in the log, Degraded until Reeve takes the next state or a resync |

## Rules for contributors

- The library and the simulator share no code that interprets messages. A helper that both could use is written twice.
- `lan` knows nothing about Reeve, and `plugin` nothing about the messages on the network.
- A key is a `Key`, whose debug output hides it. No message and no log line contains a key.
- `reeve-plugin.json` carries the `declared` section, written by hand. Its configuration fields and the names that
  `plugin/src/config.rs` reads are the same.
- `pluginTypeId` in the manifest is the name given to `plugin("tuya")`, and `executable` is the name of the package in
  `plugin/`.
- A device's id in Reeve is its Tuya device id, and stays the same from release to release.

## Testing

The tests of `lan` and `plugin` run against simulated devices. The frames, session keys and announcements in the unit
tests of `lan` were made with tinytuya, so that the library and the simulator cannot agree on the same mistake. The
readings of lights and meters are compared with the results of Home Assistant in `lan/tests/home-assistant.json`.

To try the plugin by hand, start the simulator as a program:

```bash
cargo run -p tuya-simulator -- --model plug --version 3.5
```

A line such as `19=1234` on its standard input changes a data point. Without arguments it lists its options.
