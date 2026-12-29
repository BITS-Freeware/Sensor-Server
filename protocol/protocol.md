# Home Sensor Protocol

**Version:** 0.1, a draft.

A home sensor server runs day and night on a Mac or a Linux machine at home. It collects readings from sensors, such as temperature, humidity, light, soil moisture, and rain, and keeps them. This protocol is how an app on the same network finds that server, is allowed in by its owner, and reads from it. Any app may use it.

The protocol only reads. Nothing in it changes a setting, moves a valve, or switches a heater, and the server never learns what the app is for.

| File | Holds |
| --- | --- |
| [protocol.schema.json](protocol.schema.json) | Every message, field by field |
| [protocol.py](protocol.py) | A reference in code, with a server to build an app against |
| [tests/](tests/) | Cases that a server or an app in any language must pass |
| [devices.md](devices.md), [mqtt.md](mqtt.md) | How readings reach the server, from a device or through an MQTT broker, which an app never needs |

The schema is the authority on fields, and this page on meaning. *Must*, *should*, and *may* have their usual weight in a specification.

## Requests

| Request | Answer | Token |
| --- | --- | --- |
| `GET /about` | What this is, and the versions it serves | No |
| `POST /v1/pair` | A token, for the secret in a pairing code | No |
| `DELETE /v1/pair` | Nothing (204). The token that made the request stops working | Yes |
| `GET /v1/sensors` | Every shared sensor, with its latest reading | Yes |
| `GET /v1/days` | One sensor's daily figures | Yes |
| `GET /v1/readings` | One sensor's readings | Yes |

**Everything goes over HTTP/1.1 inside TLS 1.3**, even on the same machine, so there is one rule and no exception to get wrong. A token travels in the header `Authorization: Bearer <token>`, and never in an address. Every answer has `Cache-Control: no-store`. The server sends no header that would let a web page read an answer.

### Messages

A message is one JSON object in UTF-8. Its `format` says what it is, and its `version` which version of this protocol its writer follows.

- **Every number is a whole number**, and the end of its name says the unit: `_mdegc` is thousandths of a degree Celsius, `_ppm` parts per million, `_lx` lux, `_um` micrometers, `_mm_per_s` millimeters per second, and `_s` seconds. 21.5 °C is `21500`, and 48 percent is `480000`.
- **An instant** is UTC to the millisecond, `2027-04-10T09:00:00.000Z`. **A date** is a calendar date, `2027-04-10`.
- **A name**, of a server, a sensor, or an app, is one line of 1 to 100 characters in Unicode NFC, without control characters.
- **What isn't known is left out.** `null` is never sent. A server never sends a zero that nobody measured.
- **Parameters** in an address are percent-encoded. A plus sign in a zone's name, as in `Etc/GMT+5`, is written `%2B`. A parameter that is missing, repeated, or malformed is refused, and one that the server doesn't know is ignored.

### Errors

```json
{ "format": "error", "version": "0.1", "code": "not_paired" }
```

| Status | `code` | Meaning |
| --- | --- | --- |
| 400 | `bad_request` | The request makes no sense. Asking again won't help |
| 401 | `not_paired` | No token, or one that no longer works. The app forgets its token and offers to pair again |
| 403 | `code_refused` | The secret is wrong, used, or too old, or no code is showing. The server doesn't say which |
| 404 | `not_found` | No such address, or no such sensor. A sensor that the owner doesn't share looks the same as one that doesn't exist |
| 503 | `busy` | Ask again after the seconds in `Retry-After` |

The token is checked before the address, so a stranger learns nothing from trying addresses. The server sends codes and no sentences, because the app has the words in its user's language. An app that doesn't know a code goes by the status.

### Versions

`v1` in an address is the major version. A minor version only adds: a field, a measure, a request, or a value in a list. So:

- **An app drops what it doesn't know**, and with it anything that can't stand without the part it dropped. `read` in `protocol.py` does this, and `newer` in [tests/messages.json](tests/messages.json) has cases.
- **A server ignores a field that it doesn't know** in a request.
- `GET /about` never changes. Its `paths` lists every major version that the server speaks, so an app can tell a server that is too old from one that is too new:

```json
{ "format": "about", "id": "5e4d3c2b-1a09-4f8e-9d7c-6b5a49382716", "paths": ["v1"] }
```

While the version begins with 0, any version may change anything.

## Finding the Server

The server announces itself over Bonjour (DNS-SD) as `_home-sensors._tcp`, unless its owner turns that off. Its TXT record holds `id`, the server's identifier, and `paths`, such as `v1`. It gives the name that the owner chose, or else "Home Sensors". It must not use the machine's own name, which often holds a person's.

**An announcement proves nothing**, because any device on the network can make one. It supplies an address to try, and the certificate decides. An app that has paired finds its server again by `id` after the address changes.

Where Bonjour doesn't work, the owner types an address.

### Home Only

**A server answers only its own home network until its owner says otherwise.** It closes a connection from anywhere else at once, before the TLS handshake, and sends nothing. These addresses are at home:

- the machine itself: `127.0.0.0/8` and `::1`
- private and link-local addresses: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16`, `fc00::/7`, and `fe80::/10`
- for IPv6, any address in a network that one of the server's own interfaces is on, because devices at home have public IPv6 addresses

An IPv4 address written as IPv6, such as `::ffff:192.168.1.20`, counts as the IPv4 address. `at_home` in `protocol.py` follows these rules, and [tests/addresses.json](tests/addresses.json) has cases.

A server may have a setting that lets other addresses in. It must be off at first, and only the owner can turn it on, at the machine itself or on a page that only they can reach. An app must still pair, wherever it is.

**What this doesn't see.** A VPN with private addresses counts as home, and so does whatever comes through a proxy or a tunnel at home, because the server sees only the last step. Pairing still stands in the way.

## Pairing

The server makes its own certificate when it is set up. No authority signs it, so an app trusts it by its hash alone, and pairing is how the app learns that hash.

1. The owner asks the server for a pairing code, at the machine itself or on a page that only they can reach. There is never a password that comes with the server. The server shows it as text, and as a link in a QR code.
2. The app connects, and compares the SHA-256 of the certificate it was given (in DER) with the code. **If the first 80 bits differ, it closes the connection and has sent nothing.**
3. The app sends the secret. The server answers with a token.
4. The app keeps the token, the server's `id`, and the certificate's whole hash, in the system's store for secrets. From then on, it accepts that one certificate and no other.

The code names the server by itself. So an app that finds several servers over Bonjour tries each one until a certificate fits, and nobody types an address.

### The Code

`CZB36-8P2YQ-Q77M2-17KQ2-M9XAE` is 25 symbols in five groups:

| Symbols | Hold |
| --- | --- |
| 1 to 16 | The first 80 bits of the certificate's SHA-256 |
| 17 to 24 | The secret: 40 random bits |
| 25 | A check symbol |

- The alphabet is Crockford's base 32: `0123456789ABCDEFGHJKMNPQRSTVWXYZ`. In what a person typed, spaces and hyphens are dropped, lowercase becomes uppercase, `O` reads as `0`, and `I` and `L` read as `1`.
- The check symbol is the Luhn algorithm in base 32. It catches every single wrong symbol, so an app can say "check what you typed" and keep "this isn't the server that showed the code" for when it matters.
- **Why 80 bits.** Someone who wants to pose as the server needs a certificate whose hash begins with the same 80 bits, which takes about 2^80 tries.
- **A secret works once, for five minutes.** Five wrong guesses end it, and so does a newer code.

The link is `home-sensors://pair?code=<code>&at=<host:port>`, with an `at` for each address of the server. [tests/codes.json](tests/codes.json) has cases for codes and links.

### The Messages

```json
{ "format": "pair", "version": "0.1", "secret": "7KQ2M9XA", "client": "Kitchen tablet" }
```

```json
{
  "format": "paired",
  "version": "0.1",
  "token": "q8Zl0y5mT4cW1rXb9NfHkU7eVsJ2aPdG6oLiRt3QwEA",
  "server": { "id": "5e4d3c2b-1a09-4f8e-9d7c-6b5a49382716", "name": "Home Sensors", "software": "example 1.0" }
}
```

`client` is what the owner sees in the server's list of paired apps, where they can remove one. A token is 256 random bits, lasts until it is removed, and only reads. The server keeps its hash and never the token.

## Sensors

A **sensor** is one place where things are measured. A gateway with eight probes is eight sensors. The owner names each one and chooses which are shared.

```json
{
  "format": "sensors",
  "version": "0.1",
  "server": { "id": "5e4d3c2b-1a09-4f8e-9d7c-6b5a49382716", "name": "Home Sensors", "software": "example 1.0" },
  "now": "2027-04-10T15:00:20.000Z",
  "sensors": {
    "3f0c2b1e-7a54-4c1d-9e2f-5b6a7c8d9e01": {
      "name": "Greenhouse",
      "measures": ["air_temperature", "humidity"],
      "battery": "low",
      "latest": { "at": "2027-04-10T15:00:00.000Z", "air_temperature_mdegc": 21500, "humidity_ppm": 480000 }
    }
  }
}
```

- **A sensor's identifier never changes**, even with a new name or a new battery. When a device is replaced, the owner says whether the new one carries on as the old one.
- **`now` is the server's clock.** An app whose own clock differs by more than five minutes should say so, because a wrong clock puts readings on the wrong day.
- **`latest` may be old.** An app shows how old, and never presents an old reading as the present.

| Measure | In a reading | Note |
| --- | --- | --- |
| `air_temperature` | `air_temperature_mdegc` | |
| `soil_temperature` | `soil_temperature_mdegc` | Soil, compost, or a pot |
| `humidity` | `humidity_ppm` | Relative humidity |
| `soil_moisture` | `soil_moisture_ppm` | On the device's own scale. Two devices in one bed may disagree |
| `light` | `light_lx` | Illuminance. Full sun is about 100,000 lux |
| `rain` | `rain_um` | What fell since this sensor's previous reading of rain, not a running total |
| `wind_gust` | `wind_gust_mm_per_s` | The strongest since this sensor's previous reading of wind |

**Every value is the corrected one.** When the owner has set a correction for a sensor, such as "this probe reads half a degree high", the server applies it before it answers. A new correction counts from the moment it is made, and changes no earlier reading.

A value outside the limits in the schema comes from a broken sensor, such as the −127 °C that a common probe gives when its wire is loose. The server never sends one.

## Readings

`GET /v1/readings?sensor=<id>&start=<instant>&before=<instant>` gives the readings from `start`, included, up to `before`, not included, oldest first.

An answer holds at most 1,000. If there are more, `next` is the instant of the first one left out, to use as `start` in the next request. This works because a sensor never has two readings at one instant. A reading later than the server's clock isn't sent.

```json
{
  "format": "readings",
  "version": "0.1",
  "sensor": "3f0c2b1e-7a54-4c1d-9e2f-5b6a7c8d9e01",
  "readings": [
    { "at": "2027-04-10T09:00:00.000Z", "air_temperature_mdegc": 4200, "humidity_ppm": 910000 }
  ],
  "next": "2027-04-10T09:01:00.000Z"
}
```

## Days

`GET /v1/days?sensor=<id>&start=<date>&end=<date>&zone=<time zone>` gives one record for each day from `start` to `end`, both included, that has a reading. One request covers at most 400 days.

**The app names the time zone**, an IANA name such as `America/New_York`, because a day belongs to the place and not to the machine that the server runs on. The server uses the zone for this answer and doesn't keep it.

```json
{
  "format": "days",
  "version": "0.1",
  "sensor": "3f0c2b1e-7a54-4c1d-9e2f-5b6a7c8d9e01",
  "zone": "America/New_York",
  "days": [
    {
      "on": "2027-04-10",
      "over": true,
      "air_temperature": { "low_mdegc": 4200, "mean_mdegc": 16037, "high_mdegc": 21500, "readings_count": 2, "longest_gap_s": 46800 }
    }
  ]
}
```

These figures are exact, so that two apps that ask, or two servers that hold the same readings, get the same answer:

- **A day** runs from the first instant that has its date in the zone, up to the first instant of a later date. So a day may have 23 or 25 hours, and may begin at 1 AM. A date that the zone skipped has no record.
- **`over`** is false while the day is still running. Such a day ends now, and its figures will change.
- **Each measure stands alone**, and uses only readings within the day that hold it.
- **`low` and `high`** are the least and the greatest reading.
- **`mean`** is weighted by time. Each reading stands until the next one, and the last until the day ends. The time before the first reading isn't counted. It is one exact division, rounded once, half to even. If no time has passed since the only reading, it is that reading.
- **`total`** is the sum of the day's readings of rain.
- **`longest_gap_s`** is the longest time without a reading: from the start of the day to the first, between two, or from the last to the end of the day. It is rounded up to a second.

[tests/days.json](tests/days.json) has cases for every rule.

**The gap says whether to believe the day.** A server that was off from midnight to 8 AM missed the coldest hour, and its `low` is too high. The figures are sent all the same, because only the app knows what it needs them for. An app that keeps a night's low should refuse a day whose longest gap is over two hours. That limit is our judgment, and not a measured one.

**A day can still change after it is over**, when a gateway delivers late. A server files a late reading under its own time if it is less than 14 days old. An app that keeps days should therefore ask again for the last 14 each time, and give a way to fetch everything again, for when the owner imports old readings.

**A day that is missing says nothing.** Its readings may never have been taken, or the owner may have deleted them. An app never deletes what it kept because the server no longer has it.

## Limits

- An app reads at most 4 MiB of an answer, waits at most 10 seconds for the next part of one, and follows no redirect.
- A server reads at most 4 KiB of a request's body, and gives a connection 10 seconds for its handshake and 10 for each request.
- A server shares at most 256 sensors.

## Security

| Threat | What answers it |
| --- | --- |
| Someone on the network listens | TLS 1.3, always. The server must offer the hybrid key exchange `X25519MLKEM768`, so that traffic recorded today stays closed to a future quantum computer, and must accept `X25519` from an app that lacks it |
| Another device poses as the server | The certificate is checked against the code before the secret is sent, and against the whole hash ever after. The app never offers to continue past a mismatch |
| Someone on the internet reaches the server, through a port left open or a public IPv6 address | The server closes the connection unless the owner has let other addresses in, and even then it needs a token |
| Someone guesses a secret | Five guesses at one of 2^40, within five minutes |
| A paired device is lost | The owner removes it at the server, and its token is dead at the next request |
| Someone copies the server's files | They hold hashes of tokens, which open nothing. They do hold the readings and the certificate's key, so only the server's own user may read them |
| A hostile server attacks an app | The app checks every answer against the schema, keeps to the limits above, and shows names as plain text |
| A web page in a browser at home asks the server | It has no token, and the browser won't let it read an answer |
| Readings show when a house is empty | Nothing leaves the network unless the owner lets other addresses in. The owner picks what is shared, and may keep indoor sensors out |

**Left open.** Anyone who sees a code within its five minutes can use it first. The owner then sees an app they don't know in the list, and their own app is refused. An announcement over Bonjour tells everyone on the network that a server is there.

**If the certificate is lost or replaced**, every app must pair again. That is meant: there is no way to tell a new certificate from an impostor's.

## Testing a Server or an App

| File | A server | An app |
| --- | --- | --- |
| [tests/messages.json](tests/messages.json) | Sends nothing from `invalid` | Refuses `invalid`, and reads `newer` as shown |
| [tests/codes.json](tests/codes.json) | Makes these codes and links | Reads them, and refuses the rest |
| [tests/days.json](tests/days.json) | Gives these days | |
| [tests/addresses.json](tests/addresses.json) | Answers these addresses, and closes on the rest | |
| [tests/exchanges.json](tests/exchanges.json) | Loads [tests/state.json](tests/state.json), and answers each request as shown | |
| [tests/devices.json](tests/devices.json) | Keeps these readings from these reports | |
| [tests/mqtt.json](tests/mqtt.json) | Keeps these readings from these messages, if it listens to a broker | |

```sh
python3 protocol.py check FILE...
python3 protocol.py serve tests/state.json
python3 -m unittest discover -s tests
```

`serve` prints a pairing code and answers on this machine over TLS. It keeps everything in memory, and is for building an app, and never for real use.
