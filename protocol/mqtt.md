# Readings From an MQTT Broker

Many homes have an MQTT broker already, such as Mosquitto, because Zigbee2MQTT or Home Assistant uses one. The server can listen to it. How a device sends to the server without a broker is on [another page](devices.md).

```sh
sensor-server mqtt broker localhost --user alice
sensor-server mqtt add 'zigbee2mqtt/#'
sensor-server mqtt
```

The first command asks for the password, and `--port` names a port other than 1883. The last one shows whether the server is connected. A change counts within a few seconds. As always, no app can read a new sensor until the owner shares it.

**The server only listens.** It publishes nothing, so it can't switch anything, and it asks for no topic that the owner didn't name.

## Topics

`+` in a topic stands for one level, and `#`, at the end, for all that follow. Each topic is a sensor, named by the part that the wildcard stood for, unless `--sensor` lets several topics belong to one. A broker can add at most 256 sensors.

### What the Server Knows

Without `--read`, the server looks in a JSON object for the fields that Zigbee2MQTT and rtl_433 use:

| Measure | Fields |
| --- | --- |
| `air_temperature` | `temperature` or `temperature_C` in °C, or `temperature_F` |
| `soil_temperature` | `soil_temperature` in °C |
| `humidity` | `humidity` in percent |
| `soil_moisture` | `soil_moisture` or `moisture` in percent |
| `light` | `illuminance_lux`, `illuminance`, or `light_lux` in lux |
| `rain` | `rain_mm` or `rain_in`, a running total |
| `wind_gust` | `wind_max_m_s`, `wind_max_km_h`, or `wind_max_mi_h` |

- **A thermometer beside a soil moisture probe is in the ground**, unless the same message has the humidity of the air. If that is wrong for a device, say what to read.
- **Batteries** are read only where the message says yes or no (`battery_low`, or `battery_ok`, where 0 is low). Which percentage is low depends on the device.
- **A [report](devices.md#a-report) in the server's own fields** works too, one object to a message.

### Anything Else

`--read` says where a measure stands, as `MEASURE`, `MEASURE=FIELD`, or `MEASURE=FIELD:UNIT`. Without a field, the whole message is the number. A dot reaches into an inner object. It can be given once for each measure.

**What you say comes before what the server knows.** You can listen to `zigbee2mqtt/#`, and then say what to read from the one device that needs it. That device is then read only as you said.

```sh
sensor-server mqtt add tele/balcony/SENSOR --read air_temperature=AM2301.Temperature --read humidity=AM2301.Humidity
sensor-server mqtt add zigbee2mqtt/bed --read soil_temperature=temperature --read soil_moisture=soil_moisture
```

| Measure | Units, the usual one first |
| --- | --- |
| `air_temperature`, `soil_temperature` | `c`, `f` |
| `humidity`, `soil_moisture` | `%` |
| `light` | `lx`, `w/m2` |
| `rain` | `mm`, `in` |
| `wind_gust` | `m/s`, `km/h`, `mph` |

## Home Assistant

Home Assistant's [MQTT Statestream](https://www.home-assistant.io/integrations/mqtt_statestream) publishes the state of each entity that its owner includes, as a topic of its own. Two topics can then belong to one sensor:

```yaml
mqtt_statestream:
  base_topic: home
  include:
    entities:
      - sensor.terrace_temperature
      - sensor.terrace_humidity
```

```sh
sensor-server mqtt add home/sensor/terrace_temperature/state --read air_temperature:f --sensor Terrace
sensor-server mqtt add home/sensor/terrace_humidity/state --read humidity --sensor Terrace
```

- **Give the unit that Home Assistant shows.** The message holds a number alone.
- **It publishes only what changes.** A value that stays the same for hours leaves a gap of hours in the daily figures, although nothing is wrong. Where a sensor also reaches the broker by itself, as with Zigbee2MQTT, listen to that instead.

We chose this over Home Assistant's own web interface, because a key to that one can switch everything in the house.

## How a Message Is Read

- **The time is the server's**, unless a report in the server's own fields holds `at`.
- **A message that the broker kept from before is passed over**, unless it holds `at`. The broker hands it over at each connection and doesn't say how old it is.
- **What isn't a number is passed over**, such as `unavailable`. So is a value outside its [limits](protocol.schema.json).
- **Rain is a running total**, and the server works out what fell since the last message. A total that went down has started over, and the first message only starts the count. Rain that fell while the server was off counts on the day it comes back, and the day's longest gap shows it.
- **What the broker sends while the server is off is lost.** A broker could hold it, but would hand it over without its time.

[tests/mqtt.json](tests/mqtt.json) has cases.

## Security

**The connection isn't encrypted**, like most of them at home. So the server connects only to a broker in the home network, and to no other, whatever the owner types. Someone who listens on the network could learn the password for the broker. Give the server a user of its own there that may only read, and only these topics.

The password stands in the server's database, which only the user who runs the server can read.
