# SPDX-License-Identifier: MIT OR Apache-2.0
"""Strict JSON, canonical JSON, and schema checks, for protocol.py."""
import datetime
import json
import re
import unicodedata
from pathlib import Path

import jsonschema

MAX_INT = 2**53 - 1
MAX_DEPTH = 64


class JSONError(ValueError):
    """The text is not JSON of the kind that the protocol uses."""


# ---- Strict JSON -----------------------------------------------------------------------------------------------------

def _no_duplicates(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise JSONError(f"duplicate key: {key!r}")
        out[key] = value
    return out


def _integer(text):
    if text == "-0":
        raise JSONError("negative zero is not allowed")
    if len(text) > 17 or abs(int(text)) > MAX_INT:
        raise JSONError(f"integer out of range: {text[:40]}")
    return int(text)


def _not_integer(text):
    raise JSONError(f"not an integer: {text[:40]}")


def loads(data):
    """Parse bytes or text as the protocol's JSON: UTF-8, no byte order mark, no duplicate keys, and integers only."""
    if isinstance(data, bytes):
        try:
            data = data.decode("utf-8")
        except UnicodeDecodeError as error:
            raise JSONError(f"not UTF-8: {error}") from None
    if data.startswith("\ufeff"):
        raise JSONError("byte order mark")
    try:
        value = json.loads(data, object_pairs_hook=_no_duplicates, parse_int=_integer, parse_float=_not_integer,
                           parse_constant=_not_integer)
    except json.JSONDecodeError as error:
        raise JSONError(f"not JSON: {error}") from None
    except RecursionError:
        raise JSONError("nested too deeply") from None
    _check_strings(value, 0)
    return value


def load(path):
    return loads(Path(path).read_bytes())


def _check_strings(value, depth):
    if depth > MAX_DEPTH:
        raise JSONError("nested too deeply")
    if isinstance(value, str):
        _check_string(value)
    elif isinstance(value, list):
        for item in value:
            _check_strings(item, depth + 1)
    elif isinstance(value, dict):
        for key, item in value.items():
            _check_string(key)
            _check_strings(item, depth + 1)


def _check_string(text):
    if text.isascii() and text.isprintable():
        return
    for char in text:
        code = ord(char)
        if 0xD800 <= code <= 0xDFFF:
            raise JSONError("unpaired surrogate in a string")
        if (code < 0x20 and char != "\n") or 0x7F <= code <= 0x9F:
            raise JSONError(f"control character U+{code:04X} in a string")
    if not unicodedata.is_normalized("NFC", text):
        raise JSONError(f"string is not in Unicode NFC: {text[:40]!r}")


def canonical(value):
    """RFC 8785 bytes. With integers only, that is sorted keys, no spaces, and minimal escapes."""
    if value is None or isinstance(value, bool):
        return json.dumps(value).encode()
    if isinstance(value, int):
        if abs(value) > MAX_INT:
            raise JSONError("integer out of range")
        return str(value).encode()
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False).encode("utf-8")
    if isinstance(value, list):
        return b"[" + b",".join(canonical(item) for item in value) + b"]"
    if isinstance(value, dict):
        keys = sorted(value, key=lambda key: key.encode("utf-16-be"))
        return b"{" + b",".join(canonical(key) + b":" + canonical(value[key]) for key in keys) + b"}"
    raise JSONError(f"not the protocol's JSON: {type(value).__name__}")


# ---- Schemas ---------------------------------------------------------------------------------------------------------

def _pattern(validator, pattern, instance, schema):
    # JSON Schema patterns are ECMA-262, where $ is the very end. Python's $ also matches before a final line feed.
    if isinstance(instance, str) and not re.search(re.sub(r"(?<!\\)\$", r"\\Z", pattern), instance):
        yield jsonschema.ValidationError(f"{instance!r} does not match {pattern!r}")


def _ordered(validator, names, instance, schema):
    if isinstance(instance, dict):
        present = [(name, instance[name]) for name in names if name in instance]
        for (a, x), (b, y) in zip(present, present[1:]):
            if type(x) is type(y) and x > y:
                yield jsonschema.ValidationError(f"{a} is after {b}: {x!r} > {y!r}")


def _real_date(text):
    if isinstance(text, str):
        datetime.date.fromisoformat(text[:10])
    return True


FORMATS = jsonschema.FormatChecker(formats=())
FORMATS.checks("date", raises=ValueError)(_real_date)
FORMATS.checks("date-time", raises=ValueError)(_real_date)

Validator = jsonschema.validators.extend(jsonschema.Draft202012Validator, {"pattern": _pattern, "x-ordered": _ordered})


def validator(schema, name):
    """A validator for one definition in a schema that stands alone."""
    return Validator({"$schema": schema["$schema"], "$defs": schema["$defs"], "$ref": f"#/$defs/{name}"}, format_checker=FORMATS)
