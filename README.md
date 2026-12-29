# Sensor-Server

A small server for macOS and Linux that collects readings from the sensors in and around a home, keeps them, and hands them to apps on the same network.

**Status:** being built. The server takes readings from Ecowitt gateways, from an MQTT broker such as the one that Zigbee2MQTT or Home Assistant uses, and from any device that can send to a web address. It gives them to paired apps as the draft [protocol](protocol/protocol.md) says. It hasn't met a real gateway yet. The name isn't final.

## What It Does

- **It collects and keeps readings day and night**, with the time of each one. Garden sensors come first: temperature, humidity, light, soil moisture, and rain.
- **It corrects them.** The owner can say that a probe reads half a degree high.
- **It serves them.** An app reads single readings, or exact figures for each day, through a [published protocol](protocol/protocol.md) that any app may use.

## What It Doesn't Do

- **It only reads.** It opens no valve, switches nothing, and runs no automations.
- **It has no dashboards.** Showing the readings, and saying what they mean, is up to an app.
- **It sends nothing anywhere.** It needs no account, and it answers only the home network until its owner says otherwise.

## Trying It

It needs [Rust](https://rustup.rs) and a C compiler.

```sh
cargo build --release
target/release/sensor-server run
```

In another terminal:

| Command | Does |
| --- | --- |
| `sensor-server devices add "Balcony"` | Makes an address for a gateway or a board to [send its readings to](protocol/devices.md) |
| `sensor-server mqtt broker localhost` | Listens to an [MQTT broker](protocol/mqtt.md), once `mqtt add` names a topic |
| `sensor-server sensors` | Lists the sensors that have reported, with their latest readings |
| `sensor-server sensors share 1` | Lets apps read sensor 1 |
| `sensor-server pair` | Shows a code that lets one app in |

`sensor-server help` lists the rest. Everything is kept in one folder, which `--data` can change: `~/Library/Application Support/Sensor-Server` on a Mac, and `~/.local/share/sensor-server` on Linux.

### As a Service on Debian and Ubuntu

`packaging/debian/build.sh` makes a package, for which it needs [cargo-deb](https://github.com/kornelski/cargo-deb). Once installed, the server starts with the machine, under a user of its own.

- **Begin each command with `sudo`**, as in `sudo sensor-server pair`, because only the server's own user can look into its folder, `/var/lib/sensor-server`.
- **Removing the package keeps the readings.** Purging it deletes them.

### As a Service on a Mac

```sh
sudo packaging/macos/service.sh install target/release/sensor-server
```

The server then starts with the Mac, whether or not anyone is logged in, under a user of its own.

- **Begin each command with `sudo`**, as in `sudo sensor-server pair`, because only the server's own user can look into its folder, `/Library/Application Support/Sensor-Server`.
- **Removing the service keeps the readings.** `sudo packaging/macos/service.sh remove` does that, and `purge` in place of `remove` deletes them too.

## Layout

| Folder | Holds |
| --- | --- |
| [protocol/](protocol/) | The protocol between the server and an app: the page, the schema, a reference in Python, and test cases for any language |
| [src/](src/), [tests/](tests/) | The server, in Rust |
| [docs/](docs/) | [How the server is put together](docs/design.md) |
| [packaging/](packaging/) | The services for systemd and launchd, and the package for Debian and Ubuntu |
| [tools/](tools/) | A check of the libraries' licenses |

## Taking Part

See [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem, see [SECURITY.md](SECURITY.md).

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), as you choose.

Unless you say otherwise, any contribution that you submit on purpose for inclusion in this work, as defined in the Apache 2.0 license, is licensed under both, without any other terms.
