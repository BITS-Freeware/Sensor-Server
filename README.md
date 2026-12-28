# Sensor-Server

A small server for macOS and Linux that collects readings from the sensors in and around a home, keeps them, and hands them to apps on the same network.

**Status:** being built. The [protocol](protocol/protocol.md) is written as a draft, and there is no server to run yet. The name isn't final.

## What It Does

- **It collects and keeps readings day and night**, with the time of each one. Garden sensors come first: temperature, humidity, light, soil moisture, and rain.
- **It corrects them.** The owner can say that a probe reads half a degree high.
- **It serves them.** An app reads single readings, or exact figures for each day, through a [published protocol](protocol/protocol.md) that any app may use.

## What It Doesn't Do

- **It only reads.** It opens no valve, switches nothing, and runs no automations.
- **It has no dashboards.** Showing the readings, and saying what they mean, is up to an app.
- **It sends nothing anywhere.** It needs no account, and it answers only the home network until its owner says otherwise.

## Layout

| Folder | Holds |
| --- | --- |
| [protocol/](protocol/) | The protocol between the server and an app: the page, the schema, a reference in Python, and test cases for any language |

## Taking Part

See [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem, see [SECURITY.md](SECURITY.md).

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), as you choose.

Unless you say otherwise, any contribution that you submit on purpose for inclusion in this work, as defined in the Apache 2.0 license, is licensed under both, without any other terms.
