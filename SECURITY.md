# Security policy

## Reporting a vulnerability

Report privately through GitHub private vulnerability reporting: use **Report a vulnerability** on this repository's
**Security** tab. Do not open a public issue or pull request for a vulnerability.

Include the affected version, the steps to reproduce the problem, and what an attacker gains. A problem in Reeve
itself belongs in the [Reeve repository](https://github.com/reeve-iot/reeve/security).

## Supported versions

Security fixes go into the newest release.

## What the plugin trusts

- The local keys are a secret field, which Reeve stores encrypted. The plugin never writes a key to the log or into a
  message.
- Protocol versions 3.4 and 3.5 negotiate a key for each connection and authenticate every message. Version 3.3
  encrypts with the local key but does not authenticate, and 3.1 sends the state unencrypted. The plugin cannot raise the
  version of a device.
- An announcement on the network proves nothing: its encryption uses a key that is publicly known. The plugin connects
  only to devices whose key it has, at the address the announcement came from, never at a loopback address or one named
  inside the announcement. Someone on the network can forge an announcement and so keep a device offline, or make the
  plugin use an older version of the protocol. A configured address is always used in place of the announced one.
