// SPDX-License-Identifier: MIT OR Apache-2.0
//! Everything the server keeps, in one SQLite file: its identity, its sensors, their readings, and the paired apps.
//!
//! The commands an owner types open the same file as the running server, so each change is one transaction.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, fchown};
use std::path::Path;
use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params, params_from_iter};

mod broker;

pub use broker::Broker;

use crate::code;
use crate::measure::{Correction, Measure};
use crate::when::Millis;

/// How long a pairing code lasts, and how many wrong guesses end it.
pub const CODE_LIFE: Millis = 300_000;
pub const CODE_GUESSES: i64 = 5;

/// The most sensors that a server shares.
pub const MOST_SHARED: usize = 256;

/// The most sensors that one device may add, so that a broken one can't fill the list.
const MOST_OF_ONE_DEVICE: i64 = 64;

/// The same for an MQTT broker, which speaks for many devices.
const MOST_OF_A_BROKER: i64 = 256;

/// A reading this far ahead of the clock comes from a device whose own clock is wrong.
const AHEAD_AT_MOST: Millis = 24 * 3_600_000;

/// A late reading is filed under its own time only if it is younger than this.
pub const LATE_AT_MOST: Millis = 14 * 24 * 3_600_000;

/// Each step brings the file from one version to the next. A step is never changed once it is released.
const STEPS: [&str; 2] = [
    "
    CREATE TABLE settings (name TEXT PRIMARY KEY, value ANY NOT NULL) STRICT, WITHOUT ROWID;
    CREATE TABLE sensors (
        number INTEGER PRIMARY KEY,
        id TEXT NOT NULL UNIQUE,
        source TEXT NOT NULL UNIQUE,  -- which device it is, in the words of what reads it
        name TEXT NOT NULL,
        shared INTEGER NOT NULL DEFAULT 0,
        battery TEXT CHECK (battery IN ('ok', 'low'))
    ) STRICT;
    CREATE TABLE sensor_measures (
        sensor INTEGER NOT NULL REFERENCES sensors ON DELETE CASCADE,
        measure TEXT NOT NULL,
        scale_ppm INTEGER NOT NULL DEFAULT 1000000,
        \"offset\" INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (sensor, measure)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE readings (
        sensor INTEGER NOT NULL REFERENCES sensors ON DELETE CASCADE,
        at INTEGER NOT NULL,
        air_temperature_mdegc INTEGER,
        soil_temperature_mdegc INTEGER,
        humidity_ppm INTEGER,
        soil_moisture_ppm INTEGER,
        light_lx INTEGER,
        rain_um INTEGER,
        wind_gust_mm_per_s INTEGER,
        PRIMARY KEY (sensor, at)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE devices (
        number INTEGER PRIMARY KEY AUTOINCREMENT,  -- never used again, because sensors.source names it
        name TEXT NOT NULL,
        key TEXT NOT NULL UNIQUE,
        heard_at INTEGER
    ) STRICT;
    CREATE TABLE rain_counters (
        sensor INTEGER PRIMARY KEY REFERENCES sensors ON DELETE CASCADE,
        day_um INTEGER NOT NULL,
        year_um INTEGER
    ) STRICT;
    CREATE TABLE apps (
        number INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        token_sha256 BLOB NOT NULL UNIQUE,
        paired_at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE pairing (
        only INTEGER PRIMARY KEY CHECK (only = 1),
        secret TEXT NOT NULL,
        ends_at INTEGER NOT NULL,
        guesses_left INTEGER NOT NULL
    ) STRICT;
",
    "
    CREATE TABLE topics (
        number INTEGER PRIMARY KEY AUTOINCREMENT,
        filter TEXT NOT NULL,
        sensor TEXT
    ) STRICT;
    CREATE TABLE topic_reads (
        topic INTEGER NOT NULL REFERENCES topics ON DELETE CASCADE,
        measure TEXT NOT NULL,
        field TEXT,  -- none if the whole message is the number
        unit TEXT NOT NULL,
        PRIMARY KEY (topic, measure)
    ) STRICT, WITHOUT ROWID;
",
];

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    File(io::Error),
    /// A newer version of this program wrote the file.
    Newer,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sqlite(error) => write!(f, "the database: {error}"),
            Error::File(error) => write!(f, "the database file: {error}"),
            Error::Newer => write!(f, "a newer version of Sensor-Server wrote this database"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Error::Sqlite(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::File(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sensor {
    pub number: i64,
    pub id: String,
    pub source: String,
    pub name: String,
    pub shared: bool,
    pub battery: Option<String>,
    pub measures: Vec<Measure>,
}

/// What one sensor measured at one instant, in the order of `Measure::ALL`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub at: Millis,
    pub values: Vec<(Measure, i64)>,
}

/// Something that sends readings in: a gateway with many sensors, or one sensor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub number: i64,
    pub name: String,
    pub key: String,
    pub heard_at: Option<Millis>,
}

/// Who said something: a device with an address of its own, or the MQTT broker.
#[derive(Clone, Copy, Debug)]
pub enum Speaker<'a> {
    Device(&'a Device),
    Broker,
}

impl Speaker<'_> {
    /// What the sources of its sensors begin with, and how many it may add.
    fn share(self) -> (String, i64) {
        match self {
            Speaker::Device(device) => (format!("{}/", device.number), MOST_OF_ONE_DEVICE),
            Speaker::Broker => (BROKER.to_owned(), MOST_OF_A_BROKER),
        }
    }
}

/// What the source of a sensor begins with if an MQTT broker speaks for it. No device has a number like this.
pub const BROKER: &str = "mqtt/";

/// What one part of a device said about one sensor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    /// Which sensor of the device it is. It must stay the same from report to report.
    pub part: String,
    /// What to call the sensor until its owner names it.
    pub name: String,
    pub reading: Reading,
    pub rain: Option<RainCounters>,
    pub battery_low: Option<bool>,
}

/// A rain gauge's running totals, for its own day and its own year.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RainCounters {
    pub day_um: i64,
    pub year_um: Option<i64>,
}

impl RainCounters {
    /// The counters without a yearly one that can't be right, or `None` if the daily one can't be.
    fn believable(self) -> Option<RainCounters> {
        let fits = |total: &i64| Measure::Rain.allows(*total);
        fits(&self.day_um).then_some(RainCounters { day_um: self.day_um, year_um: self.year_um.filter(fits) })
    }

    /// What fell since the counters stood at `last`. A counter that went down has started over.
    ///
    /// If the server missed the turn of a day, some of what fell belongs to a day before, and nobody can say how much. So
    /// at most today's total counts, and today's figure is right.
    fn since(self, last: RainCounters) -> i64 {
        match (self.year_um, last.year_um) {
            (Some(year), Some(before)) if year >= before => (year - before).min(self.day_um),
            (Some(year), Some(_)) if year == self.day_um => year, // the first day of a new year
            _ if self.day_um >= last.day_um => self.day_um - last.day_um,
            _ => self.day_um,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub number: i64,
    pub name: String,
    pub paired_at: Millis,
}

/// What became of a reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Yes,
    /// Older than two weeks, or more than a day ahead of the clock.
    WrongTime,
    /// Every value was outside the limits of its measure.
    Nothing,
}

pub struct Store {
    db: Connection,
}

impl Store {
    /// Open the file, and make it if it isn't there. Only this user may read it, because it holds the certificate's key.
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
        }
        // SQLite gives the files beside it the same permissions, and the same owner.
        let file = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
        let (made, folder) = (file.metadata()?, path.parent().and_then(|folder| fs::metadata(folder).ok()));
        if let Some(folder) = folder.filter(|folder| made.len() == 0 && folder.uid() != made.uid()) {
            // An administrator who types the first command must not lock out the user who runs the server.
            let _ = fchown(&file, Some(folder.uid()), Some(folder.gid()));
        }
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Store::prepare(db)
    }

    /// A store that is gone with the program, for tests.
    pub fn in_memory() -> Result<Store> {
        Store::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut db: Connection) -> Result<Store> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "secure_delete", true)?; // a deleted reading is gone from the file too
        let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = change.pragma_query_value(None, "user_version", |row| row.get(0))?;
        for step in STEPS.get(version as usize..).ok_or(Error::Newer)? {
            change.execute_batch(step)?;
        }
        change.pragma_update(None, "user_version", STEPS.len() as i64)?;
        change.commit()?;
        Ok(Store { db })
    }

    fn change(&mut self) -> Result<Transaction<'_>> {
        Ok(self.db.transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    // ---- Settings ----

    /// The server's identifier, made when it is first asked for.
    pub fn id(&mut self) -> Result<String> {
        self.made_once("id", code::new_uuid)
    }

    /// The name that the owner gave the server.
    pub fn name(&self) -> Result<String> {
        Ok(self.setting("name")?.unwrap_or_else(|| "Home Sensors".into()))
    }

    /// The port that the server listens on. IANA has the first one unassigned.
    pub fn port(&self) -> Result<u16> {
        Ok(self.setting("port")?.unwrap_or(7118))
    }

    /// The port that devices send their readings to.
    pub fn device_port(&self) -> Result<u16> {
        Ok(self.setting("device_port")?.unwrap_or(7119))
    }

    /// Whether the owner lets addresses outside the home in.
    pub fn outside(&self) -> Result<bool> {
        Ok(self.setting("outside")?.unwrap_or(false))
    }

    /// Whether the server announces itself on the network.
    pub fn announce(&self) -> Result<bool> {
        Ok(self.setting("announce")?.unwrap_or(true))
    }

    pub fn setting<T: rusqlite::types::FromSql>(&self, name: &str) -> Result<Option<T>> {
        let mut found = self.db.prepare_cached("SELECT value FROM settings WHERE name = ?1")?;
        Ok(found.query_row([name], |row| row.get(0)).optional()?)
    }

    pub fn set(&mut self, name: &str, value: impl rusqlite::ToSql) -> Result<()> {
        set(&self.db, name, value).map(drop)
    }

    /// A setting that is made once and never changes, even if two programs make it at the same moment.
    pub fn made_once<T: rusqlite::types::FromSql + rusqlite::ToSql>(&mut self, name: &str, make: impl FnOnce() -> T) -> Result<T> {
        if self.setting::<T>(name)?.is_none() {
            self.db.execute("INSERT INTO settings VALUES (?1, ?2) ON CONFLICT DO NOTHING", params![name, make()])?;
        }
        Ok(self.db.query_row("SELECT value FROM settings WHERE name = ?1", [name], |row| row.get(0))?)
    }

    // ---- Sensors ----

    /// The number of the sensor that `source` names. A new one starts unshared, until the owner has looked at it.
    pub fn sensor(&mut self, source: &str, name: &str, measures: &[Measure]) -> Result<i64> {
        let change = self.change()?;
        let number = sensor(&change, source, name, measures)?;
        change.commit()?;
        Ok(number)
    }

    pub fn sensors(&self) -> Result<Vec<Sensor>> {
        let mut measures = self.db.prepare_cached("SELECT measure FROM sensor_measures WHERE sensor = ?1")?;
        let mut rows = self.db.prepare_cached("SELECT number, id, source, name, shared, battery FROM sensors ORDER BY number")?;
        let found = rows.query_map([], |row| {
            Ok(Sensor {
                number: row.get(0)?,
                id: row.get(1)?,
                source: row.get(2)?,
                name: row.get(3)?,
                shared: row.get(4)?,
                battery: row.get(5)?,
                measures: Vec::new(),
            })
        })?;
        let mut out = Vec::new();
        for sensor in found {
            let mut sensor = sensor?;
            let names = measures.query_map([sensor.number], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            sensor.measures = Measure::ALL.into_iter().filter(|m| names.iter().any(|name| name == m.name())).collect();
            out.push(sensor);
        }
        Ok(out)
    }

    /// The number of a shared sensor, by its identifier.
    pub fn shared_sensor(&self, id: &str) -> Result<Option<i64>> {
        let mut found = self.db.prepare_cached("SELECT number FROM sensors WHERE id = ?1 AND shared")?;
        Ok(found.query_row([id], |row| row.get(0)).optional()?)
    }

    /// Whether there was such a sensor.
    pub fn rename_sensor(&mut self, number: i64, name: &str) -> Result<bool> {
        Ok(self.db.execute("UPDATE sensors SET name = ?2 WHERE number = ?1", params![number, name])? > 0)
    }

    /// False if there is no such sensor, or if `MOST_SHARED` are shared already.
    pub fn share_sensor(&mut self, number: i64, shared: bool) -> Result<bool> {
        let changed = self.db.execute(
            "UPDATE sensors SET shared = ?2 WHERE number = ?1
             AND (shared OR NOT ?2 OR (SELECT count(*) FROM sensors WHERE shared) < ?3)",
            params![number, shared, MOST_SHARED as i64],
        )?;
        Ok(changed > 0)
    }

    /// `None` for a device that doesn't say.
    pub fn set_battery(&mut self, number: i64, low: Option<bool>) -> Result<()> {
        let state = low.map(battery);
        self.db.execute("UPDATE sensors SET battery = ?2 WHERE number = ?1", params![number, state])?;
        Ok(())
    }

    /// Correct what the sensor measures from now on. Earlier readings stay as they are.
    pub fn correct(&mut self, number: i64, measure: Measure, correction: Correction) -> Result<bool> {
        let changed = self.db.execute(
            "UPDATE sensor_measures SET scale_ppm = ?3, \"offset\" = ?4 WHERE sensor = ?1 AND measure = ?2",
            params![number, measure.name(), correction.scale_ppm, correction.offset],
        )?;
        Ok(changed > 0)
    }

    pub fn correction(&self, number: i64, measure: Measure) -> Result<Correction> {
        correction(&self.db, number, measure)
    }

    /// Let the sensor `old` carry on with the device of the sensor `new`, which it takes over with its readings and its
    /// corrections. False if either isn't there.
    pub fn replace_sensor(&mut self, old: i64, new: i64) -> Result<bool> {
        let change = self.change()?;
        let find = |number: i64| {
            let sql = "SELECT source, battery FROM sensors WHERE number = ?1";
            change.query_row(sql, [number], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))).optional()
        };
        let (Some(_), Some((source, battery)), true) = (find(old)?, find(new)?, old != new) else { return Ok(false) };
        change.execute("UPDATE OR IGNORE readings SET sensor = ?1 WHERE sensor = ?2", [old, new])?;
        for table in ["sensor_measures", "rain_counters"] {
            change.execute(&format!("DELETE FROM {table} WHERE sensor = ?1"), [old])?;
            change.execute(&format!("UPDATE {table} SET sensor = ?1 WHERE sensor = ?2"), [old, new])?;
        }
        change.execute("DELETE FROM sensors WHERE number = ?1", [new])?;
        change.execute("UPDATE sensors SET source = ?2, battery = ?3 WHERE number = ?1", params![old, source, battery])?;
        change.commit()?;
        Ok(true)
    }

    /// Delete a sensor and every reading it gave. Whether there was one.
    pub fn delete_sensor(&mut self, number: i64) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM sensors WHERE number = ?1", [number])? > 0)
    }

    // ---- Devices ----

    /// Let a device send readings in. The answer is the key in its address.
    pub fn add_device(&mut self, name: &str) -> Result<String> {
        let key = code::new_key();
        self.db.execute("INSERT INTO devices (name, key) VALUES (?1, ?2)", params![name, key])?;
        Ok(key)
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let mut rows = self.db.prepare_cached("SELECT number, name, key, heard_at FROM devices ORDER BY number")?;
        let found =
            rows.query_map([], |row| Ok(Device { number: row.get(0)?, name: row.get(1)?, key: row.get(2)?, heard_at: row.get(3)? }))?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    }

    /// The device whose address holds this key. It takes as long to find none as to find one.
    pub fn device_with(&self, key: &str) -> Result<Option<Device>> {
        let mut devices = self.devices()?;
        devices.retain(|device| verify_slices_are_equal(device.key.as_bytes(), key.as_bytes()).is_ok());
        Ok(devices.pop())
    }

    /// Stop listening to a device. Its sensors stay, with their readings. Whether there was such a device.
    pub fn remove_device(&mut self, number: i64) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM devices WHERE number = ?1", [number])? > 0)
    }

    /// Keep everything that a device or the broker said at once, or nothing if that fails. The answer is how many readings were kept.
    pub fn hear(&mut self, speaker: Speaker<'_>, all: &[Heard], now: Millis) -> Result<usize> {
        let change = self.change()?;
        match speaker {
            Speaker::Device(device) => change.execute("UPDATE devices SET heard_at = ?2 WHERE number = ?1", [device.number, now])?,
            Speaker::Broker => set(&change, "mqtt_heard_at", now)?,
        };
        let mut kept = 0;
        for heard in all {
            let mut measures: Vec<Measure> = heard.reading.values.iter().map(|&(measure, _)| measure).collect();
            measures.extend(heard.rain.map(|_| Measure::Rain));
            let Some(number) = sensor_of(&change, speaker, heard, &measures)? else { continue };
            let mut reading = heard.reading.clone();
            if let Some(counters) = heard.rain.and_then(RainCounters::believable) {
                reading.values.extend(count_rain(&change, number, reading.at, counters, now)?.map(|fell| (Measure::Rain, fell)));
            }
            if let Some(low) = heard.battery_low {
                change.execute("UPDATE sensors SET battery = ?2 WHERE number = ?1", params![number, battery(low)])?;
            }
            kept += usize::from(record(&change, number, &reading, now)? == Kept::Yes);
        }
        change.commit()?;
        Ok(kept)
    }

    // ---- Readings ----

    /// Keep what a sensor measured. A value outside its limits comes from a broken sensor, and is dropped. A second
    /// reading at one instant adds what the first one lacks, and replaces the rest.
    pub fn record(&mut self, number: i64, reading: &Reading, now: Millis) -> Result<Kept> {
        record(&self.db, number, reading, now)
    }

    /// A sensor's readings from `start` on and before `before`, in order, at most `most`.
    pub fn readings(&self, number: i64, start: Millis, before: Millis, most: usize) -> Result<Vec<Reading>> {
        self.some_readings("at >= ?2 AND at < ?3 ORDER BY at LIMIT ?4", params![number, start, before, most as i64])
    }

    /// The last reading up to `now`.
    pub fn latest(&self, number: i64, now: Millis) -> Result<Option<Reading>> {
        Ok(self.some_readings("at <= ?2 ORDER BY at DESC LIMIT 1", params![number, now])?.pop())
    }

    fn some_readings(&self, which: &str, given: &[&dyn rusqlite::ToSql]) -> Result<Vec<Reading>> {
        let fields = Measure::ALL.map(Measure::field).join(", ");
        let mut rows = self.db.prepare_cached(&format!("SELECT at, {fields} FROM readings WHERE sensor = ?1 AND {which}"))?;
        let found = rows.query_map(given, |row| {
            let mut values = Vec::new();
            for (place, measure) in Measure::ALL.into_iter().enumerate() {
                if let Some(value) = row.get(place + 1)? {
                    values.push((measure, value));
                }
            }
            Ok(Reading { at: row.get(0)?, values })
        })?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    }

    // ---- Pairing ----

    /// Begin pairing. A new secret ends the last one.
    pub fn show_secret(&mut self, secret: &str, now: Millis) -> Result<()> {
        self.db.execute("INSERT OR REPLACE INTO pairing VALUES (1, ?1, ?2, ?3)", params![secret, now + CODE_LIFE, CODE_GUESSES])?;
        Ok(())
    }

    /// Whether `secret` still lets an app in.
    pub fn is_showing(&self, secret: &str, now: Millis) -> Result<bool> {
        Ok(self.db.query_row("SELECT count(*) FROM pairing WHERE secret = ?1 AND ends_at > ?2", params![secret, now], |row| row.get(0))?)
    }

    /// The token of the app that `secret` lets in, or `None` if it lets nobody in. It works once.
    pub fn pair(&mut self, secret: &str, app: &str, now: Millis) -> Result<Option<String>> {
        let change = self.change()?;
        let shown: Option<(String, Millis)> =
            change.query_row("SELECT secret, ends_at FROM pairing", [], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
        let Some((right, ends_at)) = shown else { return Ok(None) };
        if now >= ends_at {
            return Ok(None);
        }
        if verify_slices_are_equal(right.as_bytes(), secret.as_bytes()).is_err() {
            change.execute("UPDATE pairing SET guesses_left = guesses_left - 1", [])?;
            change.execute("DELETE FROM pairing WHERE guesses_left <= 0", [])?;
            change.commit()?;
            return Ok(None);
        }
        let token = data_encoding::BASE64URL_NOPAD.encode(&code::random::<32>());
        change.execute("DELETE FROM pairing", [])?;
        change
            .execute("INSERT INTO apps (name, token_sha256, paired_at) VALUES (?1, ?2, ?3)", params![app, sha256(token.as_bytes()), now])?;
        change.commit()?;
        Ok(Some(token))
    }

    /// The number of the app that holds this token.
    pub fn app_with(&self, token: &str) -> Result<Option<i64>> {
        let mut found = self.db.prepare_cached("SELECT number FROM apps WHERE token_sha256 = ?1")?;
        Ok(found.query_row([sha256(token.as_bytes())], |row| row.get(0)).optional()?)
    }

    pub fn apps(&self) -> Result<Vec<App>> {
        let mut rows = self.db.prepare_cached("SELECT number, name, paired_at FROM apps ORDER BY number")?;
        let found = rows.query_map([], |row| Ok(App { number: row.get(0)?, name: row.get(1)?, paired_at: row.get(2)? }))?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    }

    /// End an app's access. Whether there was such an app.
    pub fn remove_app(&mut self, number: i64) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM apps WHERE number = ?1", [number])? > 0)
    }
}

fn set(db: &Connection, name: &str, value: impl rusqlite::ToSql) -> Result<usize> {
    let sql = "INSERT INTO settings VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value";
    Ok(db.prepare_cached(sql)?.execute(params![name, value])?)
}

fn sensor(db: &Connection, source: &str, name: &str, measures: &[Measure]) -> Result<i64> {
    let sql = "INSERT INTO sensors (id, source, name) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING";
    db.prepare_cached(sql)?.execute(params![code::new_uuid(), source, name])?;
    let number = db.query_row("SELECT number FROM sensors WHERE source = ?1", [source], |row| row.get(0))?;
    for measure in measures {
        let sql = "INSERT INTO sensor_measures (sensor, measure) VALUES (?1, ?2) ON CONFLICT DO NOTHING";
        db.prepare_cached(sql)?.execute(params![number, measure.name()])?;
    }
    Ok(number)
}

/// The sensor that this part of a device is, or `None` for a new one past what the speaker may add.
fn sensor_of(db: &Connection, speaker: Speaker<'_>, heard: &Heard, measures: &[Measure]) -> Result<Option<i64>> {
    let (prefix, most) = speaker.share();
    let source = format!("{prefix}{}", heard.part);
    let known: bool = db.query_row("SELECT count(*) FROM sensors WHERE source = ?1", [&source], |row| row.get(0))?;
    let held = "SELECT count(*) FROM sensors WHERE substr(source, 1, length(?1)) = ?1";
    if !known && db.query_row(held, [prefix], |row| row.get::<_, i64>(0))? >= most {
        return Ok(None);
    }
    sensor(db, &source, &heard.name, measures).map(Some)
}

fn correction(db: &Connection, number: i64, measure: Measure) -> Result<Correction> {
    let mut found = db.prepare_cached("SELECT scale_ppm, \"offset\" FROM sensor_measures WHERE sensor = ?1 AND measure = ?2")?;
    let found = found.query_row(params![number, measure.name()], |row| Ok(Correction { scale_ppm: row.get(0)?, offset: row.get(1)? }));
    Ok(found.optional()?.unwrap_or(Correction::NONE))
}

/// What fell since the sensor's last report, which it gives as running totals. The first report only starts the count.
/// The count moves on only if `record` will keep what fell, so that the next report still holds what this one lost.
fn count_rain(db: &Connection, number: i64, at: Millis, counters: RainCounters, now: Millis) -> Result<Option<i64>> {
    let sql = "SELECT day_um, year_um FROM rain_counters WHERE sensor = ?1";
    let last = db.query_row(sql, [number], |row| Ok(RainCounters { day_um: row.get(0)?, year_um: row.get(1)? })).optional()?;
    let fell = last.map(|last| counters.since(last));
    if !is_timely(at, now) || corrected(db, number, Measure::Rain, fell.unwrap_or(0))?.is_none() {
        return Ok(None);
    }
    let sql = "INSERT OR REPLACE INTO rain_counters VALUES (?1, ?2, ?3)";
    db.execute(sql, params![number, counters.day_um, counters.year_um])?;
    Ok(fell)
}

fn battery(low: bool) -> &'static str {
    if low { "low" } else { "ok" }
}

/// Whether a reading's own time can be right.
fn is_timely(at: Millis, now: Millis) -> bool {
    at <= now + AHEAD_AT_MOST && at > now - LATE_AT_MOST
}

/// The value to keep for a measured one, or `None` if the sensor is broken.
fn corrected(db: &Connection, number: i64, measure: Measure, value: i64) -> Result<Option<i64>> {
    if !measure.allows(value) {
        return Ok(None);
    }
    Ok(Some(correction(db, number, measure)?.apply(measure, value)).filter(|&value| measure.allows(value)))
}

/// Keep one reading. `Store::record` says how.
fn record(db: &Connection, number: i64, reading: &Reading, now: Millis) -> Result<Kept> {
    if !is_timely(reading.at, now) {
        return Ok(Kept::WrongTime);
    }
    let mut values = Vec::new();
    for &(measure, value) in &reading.values {
        values.extend(corrected(db, number, measure, value)?.map(|value| (measure, value)));
    }
    if values.is_empty() {
        return Ok(Kept::Nothing);
    }
    let columns: String = values.iter().map(|(measure, _)| format!(", {}", measure.field())).collect();
    let places: String = (3..3 + values.len()).map(|n| format!(", ?{n}")).collect();
    let updates: Vec<String> = values.iter().map(|(m, _)| format!("{0} = excluded.{0}", m.field())).collect();
    let sql =
        format!("INSERT INTO readings (sensor, at{columns}) VALUES (?1, ?2{places}) ON CONFLICT DO UPDATE SET {}", updates.join(", "));
    let given = [number, reading.at].into_iter().chain(values.iter().map(|&(_, value)| value));
    db.prepare_cached(&sql)?.execute(params_from_iter(given.map(Sql::Integer)))?;
    Ok(Kept::Yes)
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, data).as_ref().try_into().expect("32 bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_since_the_last_report() {
        let at = |day_um, year_um| RainCounters { day_um, year_um };
        for (name, last, now, fell) in [
            ("nothing", at(500, Some(9000)), at(500, Some(9000)), 0),
            ("more", at(500, Some(9000)), at(800, Some(9300)), 300),
            ("a new day", at(500, Some(9000)), at(0, Some(9000)), 0),
            ("a new day, with rain", at(500, Some(9000)), at(200, Some(9200)), 200),
            ("days were missed, and only today's rain is known to be today's", at(500, Some(9000)), at(700, Some(12_000)), 700),
            ("a new year", at(500, Some(9000)), at(100, Some(100)), 100),
            ("a new year that the server missed, with more rain than the last day", at(500, Some(9000)), at(700, Some(700)), 700),
            ("no yearly counter", at(500, None), at(800, None), 300),
            ("no yearly counter, and a new day", at(500, None), at(200, None), 200),
            ("the owner set the yearly total by hand", at(500, Some(9000)), at(500, Some(400_000)), 500),
        ] {
            assert_eq!(now.since(last), fell, "{name}");
        }
    }

    #[test]
    fn a_refused_amount_of_rain_is_not_forgotten() {
        let mut store = Store::in_memory().unwrap();
        store.add_device("Balcony").unwrap();
        let device = store.devices().unwrap().remove(0);
        let hear = |store: &mut Store, at, day_um| {
            let reading = Reading { at, values: Vec::new() };
            let rain = Some(RainCounters { day_um, year_um: None });
            let heard = Heard { part: "rain".into(), name: "Rain".into(), reading, rain, battery_low: None };
            store.hear(Speaker::Device(&device), &[heard], 1000).unwrap()
        };
        assert_eq!(hear(&mut store, 1000, 100), 0);
        store.correct(1, Measure::Rain, Correction { scale_ppm: 1_000_000_000, offset: 0 }).unwrap();
        assert_eq!(hear(&mut store, 1001, 200_100), 0, "200 m of rain once it is corrected");
        store.correct(1, Measure::Rain, Correction::NONE).unwrap();
        assert_eq!(hear(&mut store, 1002, 200_200), 1);
        assert_eq!(hear(&mut store, 1000 + 2 * AHEAD_AT_MOST, 200_300), 0, "a wrong clock");
        assert_eq!(hear(&mut store, 1003, 200_400), 1);
        let kept: Vec<i64> = store.readings(1, 0, 9000, 9).unwrap().iter().map(|reading| reading.values[0].1).collect();
        assert_eq!(kept, [200_100, 200]);
    }
}
