# Sending Readings In

This page is for whoever connects a sensor to the server. How an app reads from the server is on [another page](protocol.md), and so is how the server listens to an [MQTT broker](mqtt.md).

The owner makes an address for each device with `sensor-server devices add`. A device can be a gateway with many sensors or a single board. It sends what it measured to that address, as often as it likes. Once a minute is plenty for a garden.

```sh
curl -X POST http://192.168.1.20:7119/v1/in/CZB368P2YQQ77M21 \
  -d '{ "air_temperature_mdegc": 21500, "humidity_ppm": 480000 }'
```

## A Report

A report is a `POST` with a JSON object, or a list of up to 500 of them. A whole report is at most 64 KiB.

| Field | Meaning | If it is left out |
| --- | --- | --- |
| `air_temperature_mdegc` and the other [measures](protocol.md#sensors) | What was measured, in whole numbers. At least one | The sensor didn't measure it |
| `sensor` | Which of the device's sensors this is, on one line of at most 100 characters. It must stay the same | The device is one sensor |
| `at` | When it was measured, such as `2027-04-10T09:00:00.000Z` | Now, by the server's clock |
| `battery` | `ok` or `low` | The device doesn't say |

```json
[
  { "sensor": "bed 1", "at": "2027-04-10T09:00:00.000Z", "soil_moisture_ppm": 310000, "soil_temperature_mdegc": 9800 },
  { "sensor": "bed 2", "at": "2027-04-10T09:00:00.000Z", "soil_moisture_ppm": 275000, "battery": "low" }
]
```

- **A device without a clock leaves out `at`.** One that was offline can send what it saved, up to 14 days back.
- **`rain_um` is what fell since the last reading**, and `wind_gust_mm_per_s` the strongest gust since then.
- **A new sensor isn't shared** until the owner shares it. The owner may also give it another name, which changes nothing for the device.
- **One device can add at most 64 sensors.**

## The Answer

```json
{ "kept": 2, "dropped": 0 }
```

A reading is dropped if every value is outside its [limits](protocol.schema.json), if it is 14 days old or older, or if it is more than a day ahead of the server's clock. Sending it again won't help.

| Status | Meaning |
| --- | --- |
| 200 | The server has it. The device can forget it |
| 400 | The report makes no sense, and nothing in it was kept |
| 404 | No device has this address |
| 503 | Try again after the seconds in `Retry-After` |

A repeated report does no harm if it holds `at`, because a sensor has one reading for each instant.

## Ecowitt

Gateways and weather stations by Ecowitt, and those that others sell with the same app, can send to the same address. In the app, open the customized upload, choose the protocol **Ecowitt**, and fill in the server, the path, and the port that `devices add` shows.

| Sensor | Fields | Measures |
| --- | --- | --- |
| Indoors | `tempinf`, `humidityin` | Air temperature and humidity |
| Outdoors | `tempf`, `humidity`, `solarradiation`, `windgustmph` | Air temperature, humidity, light, and wind gusts |
| Rain Gauge | `dailyrainin`, `yearlyrainin` | Rain |
| Rain Gauge Without Moving Parts | `drain_piezo`, `yrain_piezo` | Rain |
| Thermometer 1 to 8 | `temp1f`, `humidity1` | Air temperature and humidity |
| Soil Moisture 1 to 16 | `soilmoisture1` | Soil moisture |
| Probe 1 to 8 | `tf_ch1` | Soil temperature |
| Soil Probe 1 to 16 | `soil_ec_temp1`, `soil_ec_hum1` | Soil temperature and soil moisture |

- **Rain comes as running totals**, and the server works out what fell since the last report. The first report only starts the count. If the server missed the end of a day, it counts at most what fell today, because nobody can say when the rest fell. A total that can't be right is passed over, and the count goes on from the last good one.
- **Light comes as watts per square meter.** The station measures lux and divides by 126.7, and the server multiplies it back.
- **Batteries** are read only where the station says yes or no (`wh65batt`, `wh26batt`, `wh25batt`, and `batt1` to `batt8`). The others report a voltage, and we haven't found which voltage is low.
- **The time is the server's**, because some models don't send theirs.

We wrote this from the fields that the gateways are known to send, and haven't tried it with a real one yet.

## Security

**This address has no encryption**, because Ecowitt's gateways and many small boards can't use it. So it is kept apart from the address that apps use:

- It takes readings and gives nothing back but the counts above.
- It answers only the home network, whatever the owner's setting for apps says.
- It is open only while the owner has a device in the list.
- Each device has its own key of 80 random bits in its address. The owner can remove a device, and its key is dead at once.

Someone on the home network who listens can learn a key and send false readings. They can't read anything with it. Don't let anything that matters, such as heating, depend on a reading from here alone.
