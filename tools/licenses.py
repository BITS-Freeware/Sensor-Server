#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check that every library built into the server has a license that fits both of ours.

    python3 tools/licenses.py
"""
import json
import re
import subprocess
import sys

# Each of these asks for its notice to be kept, and nothing about the rest of the program.
FITS = {"0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0",
        "CDLA-Permissive-2.0", "ISC", "MIT", "MIT-0", "OpenSSL", "Unicode-3.0", "Unlicense", "Zlib"}


def fits(expression):
    """Whether an SPDX expression can be met with licenses from FITS. AND binds tighter than OR."""
    tokens = re.findall(r"[()]|[^\s()]+(?: WITH [^\s()]+)?", expression.replace("/", " OR "))

    def either():
        good = both()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            good = both() or good
        return good

    def both():
        good = one()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            good = one() and good
        return good

    def one():
        token = tokens.pop(0)
        if token != "(":
            return token in FITS
        good = either()
        tokens.pop(0)
        return good

    return either()


def main():
    assert fits("MIT OR GPL-3.0") and fits("(MIT OR GPL-3.0) AND ISC") and not fits("MIT AND GPL-3.0") and fits("MIT/Apache-2.0")
    data = json.loads(subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1"],
                                     check=True, capture_output=True, text=True).stdout)
    bad = [p for p in data["packages"] if not fits(p["license"] or "unknown")]
    for package in bad:
        print(f"{package['name']} {package['version']}: {package['license']}")
    print(f"{len(data['packages'])} packages checked, {len(bad)} with a license that doesn't fit.")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
