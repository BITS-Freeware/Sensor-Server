#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The home sensor protocol in code: a reference for protocol.md, not a server to run at home.

    python3 protocol.py check FILE...        # check messages against the schema
    python3 protocol.py serve STATE [PORT]   # serve a state file over TLS on this machine, to build an app against

A state file has the form of tests/state.json. `serve` needs the openssl command, and prints a pairing code.
"""
import argparse
import datetime
import functools
import hashlib
import hmac
import http.server
import ipaddress
import json
import re
import secrets
import ssl
import subprocess
import sys
import tempfile
import urllib.parse
import zoneinfo
from fractions import Fraction
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import strictjson as lib  # noqa: E402

VERSION = "0.1"
SCHEMA = lib.load(Path(__file__).resolve().parent / "protocol.schema.json")
MAX_DAYS = 400
PAGE = 1000
MAX_BODY_BYTES = 4096
CODE_LIFE_MS = 300_000
CODE_GUESSES = 5
SYMBOLS = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"  # Crockford's base 32: no I, L, O, or U

# What a day says of each measure: the unit, and the figures.
MEASURES = {
    "air_temperature": ("mdegc", "spread"),
    "soil_temperature": ("mdegc", "spread"),
    "humidity": ("ppm", "spread"),
    "soil_moisture": ("ppm", "spread"),
    "light": ("lx", "spread"),
    "rain": ("um", "total"),
    "wind_gust": ("mm_per_s", "high"),
}


class ProtocolError(ValueError):
    """Not a message, a pairing code, or a link of this protocol."""


# ---- Messages --------------------------------------------------------------------------------------------------------

@functools.cache
def _validator(name):
    return lib.validator(SCHEMA, name)


def check(message):
    """Refuse a message that this version would not send."""
    name = message.get("format") if isinstance(message, dict) else None
    if name not in {ref["$ref"].rsplit("/", 1)[1] for ref in SCHEMA["anyOf"]}:
        raise ProtocolError(f"unknown format: {name!r}")
    for error in _validator(name).iter_errors(message):
        raise ProtocolError(f"{error.json_path}: {error.message}")
    return message


def read(data):
    """What an app takes from an answer: it drops every field, measure, and value that a newer server added,
    and whatever can't do without what was dropped."""
    message = lib.loads(data)
    name = message.get("format") if isinstance(message, dict) else None
    if name not in SCHEMA["$defs"]:
        raise ProtocolError(f"unknown format: {name!r}")
    return check(_known(message, SCHEMA["$defs"][name]))


_UNKNOWN = object()


def _known(value, schema):
    while "$ref" in schema:
        schema = SCHEMA["$defs"][schema["$ref"].rsplit("/", 1)[1]]
    if "enum" in schema and value not in schema["enum"]:
        return _UNKNOWN
    if isinstance(value, dict):
        fields, others = schema.get("properties", {}), schema.get("additionalProperties")
        pairs = [(k, _known(v, fields.get(k) or others)) for k, v in value.items() if k in fields or others]
        out = {k: v for k, v in pairs if v is not _UNKNOWN}
        whole = len(out) >= schema.get("minProperties", 0) and out.keys() >= set(schema.get("required", ()))
        return out if whole else _UNKNOWN
    if isinstance(value, list) and "items" in schema:
        out = [item for item in (_known(v, schema["items"]) for v in value) if item is not _UNKNOWN]
        return out if len(out) >= schema.get("minItems", 0) else _UNKNOWN
    return value


# ---- Pairing codes ---------------------------------------------------------------------------------------------------

def _check_symbol(symbols):
    """The Luhn algorithm in base 32. It catches every single wrong symbol."""
    total = 0
    for place, symbol in enumerate(reversed(symbols)):
        value = SYMBOLS.index(symbol) * (2 if place % 2 == 0 else 1)
        total += value // 32 + value % 32
    return SYMBOLS[-total % 32]


def prefix(certificate_sha256):
    """The first 80 bits of the certificate's hash, as 16 symbols."""
    number = int(certificate_sha256[:20], 16)
    return "".join(SYMBOLS[number >> shift & 31] for shift in range(75, -1, -5))


def make_code(certificate_sha256, secret):
    symbols = prefix(certificate_sha256) + secret
    symbols += _check_symbol(symbols)
    return "-".join(symbols[i:i + 5] for i in range(0, 25, 5))


def read_code(text):
    """(certificate prefix, secret) from what a person typed."""
    symbols = re.sub(r"[\s-]", "", text).upper().translate(str.maketrans("OIL", "011"))
    if len(symbols) != 25 or set(symbols) - set(SYMBOLS):
        raise ProtocolError("not a pairing code")
    if _check_symbol(symbols[:24]) != symbols[24]:
        raise ProtocolError("mistyped")
    return symbols[:16], symbols[16:24]


def make_link(code, addresses):
    return "home-sensors://pair?" + urllib.parse.urlencode([("code", code), *(("at", a) for a in addresses)])


def read_link(text):
    """(certificate prefix, secret, addresses) from the link in a QR code."""
    parts = urllib.parse.urlsplit(text)
    if parts.scheme != "home-sensors" or parts.netloc != "pair":
        raise ProtocolError("not a pairing link")
    query = urllib.parse.parse_qs(parts.query)
    if len(query.get("code", [])) != 1:
        raise ProtocolError("not a pairing link")
    return (*read_code(query["code"][0]), query.get("at", []))


# ---- Days ------------------------------------------------------------------------------------------------------------

UTC = datetime.timezone.utc
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=UTC)
MS = datetime.timedelta(milliseconds=1)


def to_ms(instant):
    return (datetime.datetime.fromisoformat(instant) - EPOCH) // MS


def to_instant(ms):
    return (EPOCH + ms * MS).strftime("%Y-%m-%dT%H:%M:%S.") + f"{ms % 1000:03}Z"


def day_start(date, zone):
    """The first instant, in milliseconds, whose date in the zone is `date` or later."""
    def reached(second):
        return (EPOCH + datetime.timedelta(seconds=second)).astimezone(zone).date() >= date
    midnight = (datetime.datetime(date.year, date.month, date.day, tzinfo=UTC) - EPOCH) // datetime.timedelta(seconds=1)
    before, after = midnight - 172_800, midnight + 172_800
    while after - before > 1:
        middle = (before + after) // 2
        before, after = (before, middle) if reached(middle) else (middle, after)
    return after * 1000


def summarize(measure, series, start, end):
    """One measure of one day. `series` holds (milliseconds, value), in order, all from start up to but not including
    end. For a day that is still running, end is now, and a reading may fall on it."""
    unit, kind = MEASURES[measure]
    times, values = zip(*series)
    edges = [start, *times, end]
    gap = max(b - a for a, b in zip(edges, edges[1:]))
    rest = {"readings_count": len(series), "longest_gap_s": -(-gap // 1000)}
    if kind == "total":
        return {f"total_{unit}": sum(values), **rest}
    if kind == "high":
        return {f"high_{unit}": max(values), **rest}
    held = [b - a for a, b in zip(times, [*times[1:], end])]  # each reading stands until the next one
    total = sum(held)
    mean = Fraction(sum(v * t for v, t in zip(values, held)), total) if total else values[-1]
    return {f"low_{unit}": min(values), f"mean_{unit}": round(mean), f"high_{unit}": max(values), **rest}


def days(readings, first, last, zone_name, now):
    """The days from first to last, both included, that have a reading. Readings are in order of time."""
    zone, out, date = zoneinfo.ZoneInfo(zone_name), [], first
    timed = [(to_ms(r["at"]), r) for r in readings]
    while date <= last:
        start, end = day_start(date, zone), day_start(date + datetime.timedelta(1), zone)
        over = end <= now
        inside = [(at, r) for at, r in timed if start <= at < end and at <= now]
        day = {"on": date.isoformat(), "over": over}
        for measure, (unit, _) in MEASURES.items():
            series = [(at, r[f"{measure}_{unit}"]) for at, r in inside if f"{measure}_{unit}" in r]
            if series:
                day[measure] = summarize(measure, series, start, end if over else now)
        if len(day) > 2:
            out.append(day)
        date += datetime.timedelta(1)
    return out


# ---- The Server ------------------------------------------------------------------------------------------------------

class Refused(Exception):
    def __init__(self, status, code):
        self.status, self.code = status, code


BAD = Refused(400, "bad_request")


class Server:
    """A server that holds everything in memory. `state` has the form of tests/state.json."""

    def __init__(self, state):
        self.info = state["server"]
        self.sensors = {key: s for key, s in state["sensors"].items() if s["shared"]}
        self.tokens = set()  # hashes only
        self.pending = None  # [secret, when it ends, guesses left]

    def new_secret(self, now, secret=None):
        """Begin pairing. A new secret ends the last one."""
        secret = secret or "".join(secrets.choice(SYMBOLS) for _ in range(8))
        self.pending = [secret, now + CODE_LIFE_MS, CODE_GUESSES]
        return secret

    def handle(self, method, target, token, body, now):
        """(status, message or None) for one request at the time `now`, in milliseconds."""
        try:
            return self._route(method, urllib.parse.urlsplit(target), token, body, now)
        except Refused as refused:
            return refused.status, {"format": "error", "version": VERSION, "code": refused.code}

    def _route(self, method, target, token, body, now):
        request = (method, target.path)
        if request == ("GET", "/about"):
            return 200, {"format": "about", "id": self.info["id"], "paths": ["v1"]}
        if request == ("POST", "/v1/pair"):
            return 200, self._pair(body, now)
        digest = hashlib.sha256((token or "").encode()).hexdigest()
        if digest not in self.tokens:
            raise Refused(401, "not_paired")
        if request == ("DELETE", "/v1/pair"):
            self.tokens.discard(digest)
            return 204, None
        if request == ("GET", "/v1/sensors"):
            return 200, {"format": "sensors", "version": VERSION, "server": self.info, "now": to_instant(now),
                         "sensors": {key: self._sensor(s, now) for key, s in self.sensors.items()}}
        if request == ("GET", "/v1/days"):
            return 200, self._days(_query(target.query, sensor="uuid", start="date", end="date", zone="zone"), now)
        if request == ("GET", "/v1/readings"):
            return 200, self._readings(_query(target.query, sensor="uuid", start="instant", before="instant"), now)
        raise Refused(404, "not_found")

    def _pair(self, body, now):
        try:
            if len(body or b"") > MAX_BODY_BYTES:
                raise ProtocolError("too long")
            asked = read(body or b"")
        except ValueError:
            raise BAD from None
        if asked["format"] != "pair":
            raise BAD
        if not self.pending or now >= self.pending[1]:
            raise Refused(403, "code_refused")
        if not hmac.compare_digest(asked["secret"], self.pending[0]):
            self.pending[2] -= 1
            if not self.pending[2]:
                self.pending = None
            raise Refused(403, "code_refused")
        self.pending = None
        token = secrets.token_urlsafe(32)
        self.tokens.add(hashlib.sha256(token.encode()).hexdigest())
        return {"format": "paired", "version": VERSION, "token": token, "server": self.info}

    def _sensor(self, sensor, now):
        out = {key: sensor[key] for key in ("name", "measures", "battery") if key in sensor}
        past = [r for r in sensor["readings"] if to_ms(r["at"]) <= now]
        return {**out, "latest": past[-1]} if past else out

    def _find(self, key):
        if key not in self.sensors:
            raise Refused(404, "not_found")
        return self.sensors[key]["readings"]

    def _days(self, asked, now):
        first, last = (datetime.date.fromisoformat(asked[key]) for key in ("start", "end"))
        if not 0 <= (last - first).days < MAX_DAYS or asked["zone"] not in zoneinfo.available_timezones():
            raise BAD
        return {"format": "days", "version": VERSION, "sensor": asked["sensor"], "zone": asked["zone"],
                "days": days(self._find(asked["sensor"]), first, last, asked["zone"], now)}

    def _readings(self, asked, now):
        start, before = to_ms(asked["start"]), to_ms(asked["before"])
        if start > before:
            raise BAD
        found = [r for r in self._find(asked["sensor"]) if start <= to_ms(r["at"]) < before and to_ms(r["at"]) <= now]
        out = {"format": "readings", "version": VERSION, "sensor": asked["sensor"], "readings": found[:PAGE]}
        return {**out, "next": found[PAGE]["at"]} if len(found) > PAGE else out


def _query(text, **names):
    """The named parameters, each of its own form. One that is missing or repeated is refused, and others are ignored."""
    asked = urllib.parse.parse_qs(text, keep_blank_values=True)
    out = {}
    for name, form in names.items():
        if len(asked.get(name, [])) != 1 or not _validator(form).is_valid(asked[name][0]):
            raise BAD
        out[name] = asked[name][0]
    return out


# ---- Serving over TLS ------------------------------------------------------------------------------------------------

HOME = [ipaddress.ip_network(text) for text in (
    "127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "::1/128", "fc00::/7", "fe80::/10")]


def at_home(address, interfaces=()):
    """Whether a server answers this address before its owner lets others in. `interfaces` holds the networks that the
    server's own interfaces are on. Only the IPv6 ones count, because a public IPv4 network isn't a home."""
    address = ipaddress.ip_address(address)
    address = getattr(address, "ipv4_mapped", None) or address
    own = [n for n in map(ipaddress.ip_network, interfaces) if n.version == 6]
    return any(address in network for network in (*HOME, *own))


class _Listener(http.server.ThreadingHTTPServer):
    def verify_request(self, request, address):
        return at_home(address[0])

    def handle_error(self, request, address):
        if not isinstance(sys.exception(), OSError):  # a peer that hangs up is no fault
            super().handle_error(request, address)


def listen(server, port=0):
    """(an HTTP server on loopback, the SHA-256 of its new certificate). The caller runs serve_forever."""
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        timeout = 10

        def answer(self):
            now = (datetime.datetime.now(UTC) - EPOCH) // MS
            length = self.headers.get("Content-Length", "0")
            length = int(length) if length.isdecimal() else MAX_BODY_BYTES + 1
            body = self.rfile.read(min(length, MAX_BODY_BYTES + 1))
            self.close_connection |= length > MAX_BODY_BYTES
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            status, message = server.handle(self.command, self.path, token if scheme == "Bearer" else None, body, now)
            data = b"" if message is None else lib.canonical(check(message))
            self.send_response(status)
            self.send_header("Cache-Control", "no-store")
            if data:
                self.send_header("Content-Type", "application/json")
            if status != 204:
                self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        do_GET = do_POST = do_DELETE = do_PUT = answer

        def log_message(self, *args):
            pass

    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    with tempfile.TemporaryDirectory() as folder:
        key, certificate = Path(folder, "key.pem"), Path(folder, "certificate.pem")
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                        "-days", "3650", "-subj", "/CN=home-sensors", "-keyout", key, "-out", certificate],
                       check=True, capture_output=True)
        context.load_cert_chain(certificate, key)
        der = ssl.PEM_cert_to_DER_cert(certificate.read_text("ascii"))
    listener = _Listener(("127.0.0.1", port), Handler)
    listener.socket = context.wrap_socket(listener.socket, server_side=True, do_handshake_on_connect=False)
    return listener, hashlib.sha256(der).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check").add_argument("files", nargs="+", type=Path)
    serve = commands.add_parser("serve")
    serve.add_argument("state", type=Path)
    serve.add_argument("port", nargs="?", type=int, default=0)
    args = parser.parse_args()
    if args.command == "check":
        failed = False
        for path in args.files:
            try:
                check(lib.load(path))
            except (ValueError, OSError) as error:
                failed = True
                print(f"{path}: {error}")
        return int(failed)
    server = Server(json.loads(args.state.read_text("utf-8")))
    listener, certificate = listen(server, args.port)
    code = make_code(certificate, server.new_secret((datetime.datetime.now(UTC) - EPOCH) // MS))
    print(f"Pairing code, for five minutes: {code}")
    print(make_link(code, [f"127.0.0.1:{listener.server_address[1]}"]), flush=True)
    listener.serve_forever()


if __name__ == "__main__":
    sys.exit(main())
