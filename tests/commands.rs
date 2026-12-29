// SPDX-License-Identifier: MIT OR Apache-2.0
//! The commands that an owner types.

use std::process::{Command, Stdio};

/// As in `sensor-server settings | head -1`.
#[test]
fn a_reader_that_stops_early_is_no_error() {
    let folder = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sensor-server"));
    command.arg("--data").arg(folder.path()).arg("settings").stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = command.spawn().unwrap();
    drop(running.stdout.take());
    let ended = running.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ended.stderr), "");
    assert!(ended.status.success());
}
