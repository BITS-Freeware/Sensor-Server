// SPDX-License-Identifier: MIT OR Apache-2.0
//! The MQTT broker that the owner chose, and the topics to listen to.

use rusqlite::params;

use super::{Result, Store, set};
use crate::measure::Measure;
use crate::messages::{Read, Topic};
use crate::units::Unit;
use crate::when::Millis;

/// Where the broker is, and how to log in to it.
#[derive(Clone, PartialEq, Eq)]
pub struct Broker {
    pub host: String,
    pub port: u16,
    pub login: Option<(String, String)>,
}

impl Store {
    pub fn broker(&self) -> Result<Option<Broker>> {
        let Some(host) = self.setting("mqtt_host")? else { return Ok(None) };
        let login = self.setting("mqtt_user")?.zip(self.setting("mqtt_password")?);
        Ok(Some(Broker { host, port: self.setting("mqtt_port")?.unwrap_or(1883), login }))
    }

    /// Listen to another broker, or to none.
    pub fn set_broker(&mut self, broker: Option<&Broker>) -> Result<()> {
        let change = self.change()?;
        change.execute("DELETE FROM settings WHERE name IN ('mqtt_host', 'mqtt_port', 'mqtt_user', 'mqtt_password')", [])?;
        if let Some(broker) = broker {
            set(&change, "mqtt_host", &broker.host)?;
            set(&change, "mqtt_port", broker.port)?;
            if let Some((user, password)) = &broker.login {
                set(&change, "mqtt_user", user)?;
                set(&change, "mqtt_password", password)?;
            }
        }
        Ok(change.commit()?)
    }

    /// When a message from the broker last held a reading.
    pub fn broker_heard_at(&self) -> Result<Option<Millis>> {
        self.setting("mqtt_heard_at")
    }

    /// What the running server last said of its connection to the broker.
    pub fn broker_state(&self) -> Result<Option<String>> {
        self.setting("mqtt_state")
    }

    pub fn set_broker_state(&mut self, state: &str) -> Result<()> {
        self.set("mqtt_state", state)
    }

    pub fn topics(&self) -> Result<Vec<Topic>> {
        let mut rows = self.db.prepare_cached("SELECT number, filter, sensor FROM topics ORDER BY number")?;
        let found = rows.query_map([], |row| Ok(Topic { number: row.get(0)?, filter: row.get(1)?, sensor: row.get(2)?, reads: vec![] }))?;
        let mut topics = found.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut rows = self.db.prepare_cached("SELECT measure, field, unit FROM topic_reads WHERE topic = ?1")?;
        for topic in &mut topics {
            let found = rows.query_map([topic.number], |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get::<_, String>(2)?)))?;
            for read in found {
                let (measure, field, unit) = read?;
                let (Some(measure), Some(unit)) = (Measure::named(&measure), Unit::named(&unit)) else { continue };
                topic.reads.push(Read { measure, field, unit });
            }
            topic.reads.sort_by_key(|read| read.measure);
        }
        Ok(topics)
    }

    /// Listen to a topic. The answer is its number.
    pub fn add_topic(&mut self, filter: &str, sensor: Option<&str>, reads: &[Read]) -> Result<i64> {
        let change = self.change()?;
        change.execute("INSERT INTO topics (filter, sensor) VALUES (?1, ?2)", params![filter, sensor])?;
        let number = change.last_insert_rowid();
        for read in reads {
            let sql = "INSERT INTO topic_reads VALUES (?1, ?2, ?3, ?4)";
            change.execute(sql, params![number, read.measure.name(), read.field, read.unit.name()])?;
        }
        change.commit()?;
        Ok(number)
    }

    /// Stop listening to a topic. Its sensors stay, with their readings. Whether there was such a topic.
    pub fn remove_topic(&mut self, number: i64) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM topics WHERE number = ?1", [number])? > 0)
    }
}
