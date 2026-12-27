# Security policy

## Reporting a vulnerability

Report privately through GitHub private vulnerability reporting: use **Report a vulnerability** on this repository's
**Security** tab. Do not open a public issue or pull request for a vulnerability.

Include the affected version, the steps to reproduce the problem, and what an attacker gains. A problem in Reeve
itself belongs in the [Reeve repository](https://github.com/reeve-iot/reeve/security).

## Supported versions

Security fixes go into the newest release.

## Before you set it up

What protects the traffic between Reeve and a device depends on the version of the protocol, which the firmware of the
device decides:

| Version | Encryption | Authentication |
|---|---|---|
| 3.1 | commands only; the state is sent in plain text | none for the state, which the plugin accepts without a check |
| 3.3 | everything, with the local key | none |
| 3.4, 3.5 | everything, with a key negotiated for each connection | every message |

- **Whoever has the local key of a device and reaches it on the network controls it**, and can imitate it towards Reeve.
  The key stays the same until the device is paired again.
- In every version, someone who can alter the traffic of an open connection can repeat an earlier report. The plugin
  does not check the sequence numbers. Reeve then shows an old state until the next report, and a command that the device
  did not carry out can count as done when the repeated report has the wanted values. A repeated acknowledgement alone does
  not confirm a command.
- Announcements prove nothing, because their encryption uses a key that is publicly known. Someone on the network can forge
  one and so keep a device offline, or make the plugin use an older version of the protocol. The plugin connects only to
  devices whose key it has, at the address the announcement came from, never at a loopback address or one named inside
  the announcement. A configured address is always used in place of the announced one, but the announced version of the
  protocol still counts until a connection has worked, and after a failed one.
- Reeve stores the local keys encrypted, as a secret field. The plugin never writes a key to the log or into a message.

## What an operator must do

- Keep the devices and Reeve on a network that only trusted people and devices can use.
- Enter the address of each device in the configuration, and give the devices fixed addresses in your router. This
  protects the address, not the version of the protocol.
- Treat a local key like a password. When someone else may know it, pair the device again and enter its new key.
- Install the newest release.
