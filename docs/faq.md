# FAQ

## Problems

### The device takes the connection but does not answer

Cause: the local key is wrong, because the device was paired again or the key was copied wrongly. Or another program is
connected to the device, and it allows only one local connection. The protocol does not tell the two apart.

Fix: close the app and stop other software that controls the device locally. If that does not help, [read the
key](operations/README.md#local-keys) again.

### The device did not take the command, version 3.1

Cause: a device with version 3.1 of the protocol tells its state without a key, so it looks healthy even with a wrong one.
Only a command shows the mistake.

Fix: [read the key](operations/README.md#local-keys) again.

### The device acknowledged the command but does not report the new values

Cause: the device limits the value, or ignored the command.

Fix: none needed when Reeve shows a value near the wanted one. Otherwise check the device in its app.

### The plugin closed the connection

Cause: the device stopped answering, did not answer a command in time, or sent something damaged; the message says which.
The plugin closes such a connection and opens a new one.

Fix: none needed when it happens rarely. Otherwise check the Wi-Fi reception of the device, and whether it reacts in its app.

### The device closed the connection

Cause: the device dropped the connection several times soon after it was opened, mostly because another program connects
to it as well.

Fix: let only one program control the device locally.

### The data points do not tell what the device is

Cause: the plugin recognises plugs that measure and most lights. Other devices look too much alike.

Fix: enter `switch` or `light` as the last part of the device's line in **Devices**. Do so only when it is one: with
`switch`, every data point from 1 to 8 that is on or off becomes a channel.

### The data points do not fit the type

Cause: the type is wrong, or the device is of a kind that is not supported.

Fix: correct the type, or remove the device. See [Supported devices](../README.md#supported-devices).

### The device has not announced itself on the network

Cause: the device is off, or its broadcasts do not reach Reeve.

Fix: enter its address. See [When announcements do not reach
Reeve](operations/README.md#when-announcements-do-not-reach-reeve).

### Announcements of the devices cannot be received

Cause: another program holds one of the UDP ports 6666, 6667 and 7000 for itself, or there is no network that carries
broadcasts.

Fix: stop that program, or enter the address of every device.

### A light shows or gets the wrong brightness

Cause: some lights use the brightness range 0–255 where others use 10–1000, and do not say which. For the older bulbs the
plugin tells them apart by their colour format and by the values they report. For a dimmer with its brightness in data
point 2 it always assumes 10–1000.

Fix: none yet. Please open an issue with the data points of the light.

### A key that I entered earlier is gone

Cause: Reeve shows the field **Device keys** masked, so a change replaces the whole field.

Fix: enter the keys of all devices, not only the new one.

## Questions

### Does a device stay in its app?

Yes. The app reaches it through the cloud. On the same network the app may also use the local connection.

### Does the plugin need the internet?

No. It talks only to the devices.

### Can the plugin fetch the local keys from my Tuya account?

No. That needs an application registered with Tuya. Home Assistant signs in with a client id that Tuya issued to it, and
this plugin does not use it.
