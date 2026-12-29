# How the Server Is Put Together

One program in Rust, one SQLite file, and no other service. The [protocol](../protocol/protocol.md) says what goes over the network, and this page how the program does it and why.

| File | Holds |
| --- | --- |
| [src/main.rs](../src/main.rs) | The commands that an owner types |
| [src/network.rs](../src/network.rs) | TLS, HTTP, and who may connect |
| [src/api.rs](../src/api.rs) | The answer to each request, apart from the network |
| [src/store.rs](../src/store.rs), [src/store/](../src/store/) | The database |
| [src/devices.rs](../src/devices.rs), [src/ecowitt.rs](../src/ecowitt.rs) | What devices send in, as [protocol/devices.md](../protocol/devices.md) says |
| [src/mqtt.rs](../src/mqtt.rs), [src/messages.rs](../src/messages.rs) | The connection to an MQTT broker, and what its messages say, as [protocol/mqtt.md](../protocol/mqtt.md) says |
| [src/days.rs](../src/days.rs), [src/when.rs](../src/when.rs) | A day's figures, and when a day begins |
| [src/measure.rs](../src/measure.rs), [src/units.rs](../src/units.rs) | What can be measured, its limits, corrections, and the units that devices use |
| [src/code.rs](../src/code.rs), [src/home.rs](../src/home.rs), [src/announce.rs](../src/announce.rs) | Pairing codes, who is at home, and Bonjour |

## Choices

**The owner's commands change the same file that the running server reads.** So there is no page or port for settings that someone on the network could attack, and whoever can run the commands could read the file anyway. Each change counts at once, except the port, which counts from the next start.

**A sensor starts unshared.** Which sensors an app may read is the owner's choice, so a new device shows nothing until they make it.

**Readings are kept already corrected.** The protocol says that a new correction changes no earlier reading, so there is nothing to go back to.

**Devices have a door of their own.** Most sensors for the home can't encrypt, so they send to a second port, 7119, that takes readings and gives nothing back. It is open only while the owner has a device in the list, and no setting opens it to the internet.

**The gateway calls the server, and not the other way around**, because Ecowitt's upload has kept its fields for years, while the pages that a gateway serves change with its firmware.

**The server listens to a broker, and isn't one**, because whoever has sensors on MQTT has a broker already. The connection itself is the work of the library rumqttc, and is made to addresses at home only.

**Home Assistant comes through the broker too.** Its own web interface would need a key that can switch everything in the house, and this server only reads.

**A device's report is kept whole or not at all**, in one change to the database, so a gateway with 20 sensors writes to the disk once.

**Every reading is on the disk before the next one is taken**, so a power cut loses nothing that was already kept.

**Readings are kept for good.** One sensor with two measures and a reading every minute takes about 14 MB a year. An app that asks for 400 such days gets them in about 0.15 seconds on an ordinary Linux machine.

**The certificate and its key are one value**, so that a crash can never leave one beside the other's old partner.

**One lock guards the database**, because SQLite writes one at a time and a home has few apps. A long answer delays the next one by a fraction of a second.

**The service has a user of its own.** The owner's commands find its folder by themselves and need `sudo`. On Linux, systemd also keeps the service from everything but its folder and the network.

**On a Mac, that user must be a system user.** macOS [guards the local network](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy). Apple's page says that every launchd daemon may use it. On macOS 26.7, that held for root and for system users, but a daemon that ran as a person was refused with "No route to host". A launchd agent waits for somebody to answer a prompt on the screen, and stops when they log out.

**TLS uses AWS's cryptography library through rustls**, because it has the hybrid key exchange that the protocol asks for.

## What Protects It

- Only the user who runs the server can read its folder and its files.
- A connection from outside the home is closed before the handshake, unless the owner has turned `outside` on.
- A handshake, a request, and a quiet connection each get 10 seconds, and a connection lasts at most five minutes. One address gets at most 32 connections, and all together 256.
- Names can't hold control characters, so a paired app can't write to the owner's terminal through its name.
- The code has no `unsafe` block of its own, and the compiler refuses one.

## Not Done Yet

- No real gateway has sent to it yet. MQTT was tried with a real broker, Mosquitto, and with messages written from the documentation of Zigbee2MQTT, rtl_433, and Home Assistant.
- There is a package for Debian and Ubuntu, and none for another Linux. On a Mac, a script installs the service.
- On a Mac, no other device has tried to find the server over Bonjour yet.
