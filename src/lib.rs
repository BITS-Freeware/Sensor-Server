// SPDX-License-Identifier: MIT OR Apache-2.0
//! Collects readings from home sensors, keeps them, and serves them to apps on the same network. `protocol/protocol.md`
//! says what goes over the network, and `docs/design.md` how this program is put together.

pub mod announce;
pub mod api;
pub mod code;
pub mod days;
pub mod devices;
pub mod ecowitt;
pub mod home;
pub mod measure;
pub mod messages;
pub mod mqtt;
pub mod network;
pub mod store;
pub mod units;
pub mod when;
