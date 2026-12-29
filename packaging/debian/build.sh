#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Builds the package for Debian and Ubuntu, for the machine that this runs on. It needs cargo-deb.
set -eu
cd "$(dirname "$0")/../.."
cargo build --release --locked
python3 tools/licenses.py --texts target/licenses.txt
cargo deb --no-build --locked "$@"
