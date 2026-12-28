# Contributing

Thank you for looking. The server isn't written yet, so the most useful thing today is to read the [protocol](protocol/protocol.md) and say what your app or your sensors would need.

## Checking a Change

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
- **Dependencies** need a license that fits both of ours, and a reason.
