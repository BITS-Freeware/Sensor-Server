# Contributing

Thank you for looking. The most useful thing today is to try it with real sensors, or to read the [protocol](protocol/protocol.md) and say what your app or your sensors would need. [docs/design.md](docs/design.md) says how the server is put together.

## Checking a Change

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 tools/licenses.py
```

The package is tried with `packaging/debian/build.sh` and then `packaging/debian/try.sh`, and the service on a Mac with `packaging/macos/try.sh`, each on a machine that can be thrown away.

For the protocol and its reference:

```sh
python3 -m venv .venv && . .venv/bin/activate
pip install --require-hashes -r protocol/requirements.txt
python3 -m unittest discover -s protocol/tests
```

The tests need Python 3.12 or later and the `openssl` command.

## Rules

- **A change in behavior comes with a test**, and a fix starts with a test that fails.
- **The files in `protocol/tests/` are part of the protocol.** A server or an app in any language must agree with them, so a new rule needs a case there.
- **Test data is invented.** Never commit a real address, serial number, or place, or readings from a real home.
- **Every source file begins with** `SPDX-License-Identifier: MIT OR Apache-2.0`.
- **Dependencies** need a license that fits both of ours, which `tools/licenses.py` checks, and a reason.
