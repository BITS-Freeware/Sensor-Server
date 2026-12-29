#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check that every library built into the server has a license that fits both of ours.

    python3 tools/licenses.py
    python3 tools/licenses.py --texts FILE    also write every library's license texts, which a package must hold
"""
import argparse
import json
import pathlib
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


def texts(package):
    """The license files of one library, by their paths in it. Some hold code of others, with licenses of its own."""
    folder = pathlib.Path(package["manifest_path"]).parent
    named = re.compile(r"(licen[cs]e|copying|copyright|notice|unlicense)", re.IGNORECASE)
    code = {".c", ".go", ".h", ".json", ".pl", ".py", ".rs", ".sh", ".toml"}
    found = [path for path in folder.rglob("*") if named.match(path.name) and path.is_file() and path.suffix not in code]
    return {str(path.relative_to(folder)): path.read_text(errors="replace").strip() for path in sorted(found)}


def write_texts(packages, file):
    """Write each text once, under the names of all that use it."""
    users, missing = {}, []
    for package in packages:
        found = texts(package)
        if not found:
            missing.append(f"{package['name']} {package['version']}: {package['license']}, {package['repository'] or 'no address'}")
        for path, text in found.items():
            users.setdefault(text, []).append(f"{package['name']} {package['version']} ({path})")
    parts = ["Sensor-Server holds these libraries. Each text stands below the libraries that it belongs to."]
    if missing:
        parts.append("These come without a text of their own:\n" + "\n".join(missing))
    parts += ["\n".join(names) + "\n\n" + text for text, names in users.items()]
    file.write_text(("\n\n" + "=" * 80 + "\n\n").join(parts) + "\n")
    print(f"{len(users)} license texts written, and {len(missing)} libraries without one.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--texts", type=pathlib.Path, metavar="FILE")
    given = parser.parse_args()
    assert fits("MIT OR GPL-3.0") and fits("(MIT OR GPL-3.0) AND ISC") and not fits("MIT AND GPL-3.0") and fits("MIT/Apache-2.0")
    data = json.loads(subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1"],
                                     check=True, capture_output=True, text=True).stdout)
    bad = [p for p in data["packages"] if not fits(p["license"] or "unknown")]
    for package in bad:
        print(f"{package['name']} {package['version']}: {package['license']}")
    print(f"{len(data['packages'])} packages checked, {len(bad)} with a license that doesn't fit.")
    if given.texts:
        write_texts([p for p in data["packages"] if p["source"]], given.texts)
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
