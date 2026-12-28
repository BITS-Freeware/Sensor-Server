# SPDX-License-Identifier: MIT OR Apache-2.0
"""Tests for the home sensor protocol. addresses.json, codes.json, days.json, exchanges.json, and messages.json are part
of the contract: a server or an app in any language must give the same results on them."""
import datetime
import hashlib
import json
import re
import socket
import ssl
import sys
import threading
import unittest
import unittest.mock
import zoneinfo
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import protocol as p  # noqa: E402

lib = p.lib


def load(name):
    return json.loads((HERE / name).read_text("utf-8"))


class Messages(unittest.TestCase):
    def test_what_may_be_sent(self):
        for case in load("messages.json")["valid"]:
            with self.subTest(case["name"]):
                p.check(case["message"])

    def test_what_may_not(self):
        for case in load("messages.json")["invalid"]:
            with self.subTest(case["name"]), self.assertRaises(ValueError):
                p.check(p.lib.loads(case["text"]) if "text" in case else case["message"])

    def test_an_app_reads_a_newer_server(self):
        for case in load("messages.json")["newer"]:
            with self.subTest(case["name"]):
                self.assertEqual(p.read(json.dumps(case["message"])), case["read"])

    def test_every_measure_has_its_figures(self):
        defs = p.SCHEMA["$defs"]
        self.assertEqual(set(defs["measure"]["enum"]), set(p.MEASURES))
        self.assertEqual(set(defs["day"]["properties"]) - {"on", "over"}, set(p.MEASURES))
        self.assertEqual(set(defs["reading"]["properties"]) - {"at"}, {f"{m}_{u}" for m, (u, _) in p.MEASURES.items()})


class Codes(unittest.TestCase):
    def test_codes(self):
        for case in load("codes.json")["codes"]:
            with self.subTest(case["name"]):
                self.assertEqual(p.make_code(case["certificate_sha256"], case["secret"]), case["code"])
                for typed in [case["code"], *case.get("also_typed", [])]:
                    self.assertEqual(p.read_code(typed), (p.prefix(case["certificate_sha256"]), case["secret"]))

    def test_refused(self):
        for case in load("codes.json")["refused"]:
            with self.subTest(case["typed"]), self.assertRaisesRegex(p.ProtocolError, case["because"]):
                p.read_code(case["typed"])

    def test_links(self):
        for case in load("codes.json")["links"]:
            with self.subTest(case["link"]):
                self.assertEqual(p.read_link(case["link"]), (*p.read_code(case["code"]), case["addresses"]))
                self.assertEqual(p.read_link(p.make_link(case["code"], case["addresses"])), p.read_link(case["link"]))
        for text in ("https://pair?code=1", "home-sensors://other?code=1", "home-sensors://pair"):
            with self.subTest(text), self.assertRaises(p.ProtocolError):
                p.read_link(text)

    def test_every_single_wrong_symbol_is_caught(self):
        code = load("codes.json")["codes"][0]["code"].replace("-", "")
        for place in range(25):
            for symbol in set(p.SYMBOLS) - {code[place]}:
                with self.assertRaisesRegex(p.ProtocolError, "mistyped"):
                    p.read_code(code[:place] + symbol + code[place + 1:])


class Days(unittest.TestCase):
    def test_cases(self):
        for case in load("days.json")["cases"]:
            with self.subTest(case["name"]):
                first, last = (datetime.date.fromisoformat(case[key]) for key in ("start", "end"))
                self.assertEqual(p.days(case["readings"], first, last, case["zone"], p.to_ms(case["now"])), case["days"])

    def test_a_day_begins_at_its_first_instant_in_every_zone(self):
        second = datetime.timedelta(seconds=1)
        for name in sorted(zoneinfo.available_timezones()):
            zone = zoneinfo.ZoneInfo(name)
            for date in (datetime.date(2027, month, day) for month in (3, 4, 9, 10, 11) for day in (1, 7, 14, 28)):
                start = p.EPOCH + p.day_start(date, zone) * p.MS
                self.assertEqual(start.astimezone(zone).date(), date, name)
                self.assertLess((start - second).astimezone(zone).date(), date, name)


class Exchanges(unittest.TestCase):
    def test_conversations(self):
        for conversation in load("exchanges.json")["conversations"]:
            server, tokens = p.Server(load("state.json")), {}
            for step in conversation["steps"]:
                with self.subTest(f"{conversation['name']}: {step['name']}"):
                    now = p.to_ms(step["now"])
                    if "secret" in step:
                        server.new_secret(now, step["secret"])
                    token = tokens[step["token"]] if "token" in step else step.get("bearer")
                    body = json.dumps(step["body"]).encode() if "body" in step else None
                    status, answer = server.handle(step["method"], step["path"], token, body, now)
                    if answer is not None:
                        p.check(answer)
                    if "saves_token" in step:
                        tokens[step["saves_token"]] = answer["token"]
                        answer = {**answer, "token": "*"}
                    self.assertEqual((status, answer), (step["status"], step.get("answer")))

    def test_pages(self):
        state = load("state.json")
        key, sensor = next(iter(state["sensors"].items()))
        first = p.to_ms("2027-01-01T00:00:00.000Z")
        sensor["readings"] = [{"at": p.to_instant(first + n * 60_000), "humidity_ppm": n} for n in range(2 * p.PAGE + 1)]
        server, seen, start, pages = p.Server(state), [], "2027-01-01T00:00:00.000Z", 0
        secret = server.new_secret(first)
        body = json.dumps({"format": "pair", "version": "0.1", "secret": secret, "client": "x"}).encode()
        token = server.handle("POST", "/v1/pair", None, body, first)[1]["token"]
        while start:
            path = f"/v1/readings?sensor={key}&start={start}&before=2027-02-01T00:00:00.000Z"
            status, answer = server.handle("GET", path, token, None, p.to_ms("2027-03-01T00:00:00.000Z"))
            p.check(answer)
            seen, start, pages = seen + answer["readings"], answer.get("next"), pages + 1
        self.assertEqual((seen, pages), (sensor["readings"], 3))


class OverTheNetwork(unittest.TestCase):
    """An app's side of pairing against the reference server, over TLS."""

    @classmethod
    def setUpClass(cls):
        cls.server = p.Server(load("state.json"))
        cls.listener, cls.certificate = p.listen(cls.server)
        threading.Thread(target=cls.listener.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.listener.shutdown()
        cls.listener.server_close()

    def ask(self, method, path, trusts, headers="", body=b""):
        """Sends nothing until `trusts` has accepted the certificate's hash."""
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname, context.verify_mode = False, ssl.CERT_NONE
        with socket.create_connection(self.listener.server_address, 10) as plain, context.wrap_socket(plain) as tls:
            self.assertEqual(tls.version(), "TLSv1.3")
            seen = hashlib.sha256(tls.getpeercert(True)).hexdigest()
            if not trusts(seen):
                raise PermissionError("not the server that showed the code")
            tls.sendall(f"{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}"
                        f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
            head, _, data = b"".join(iter(lambda: tls.recv(65536), b"")).partition(b"\r\n\r\n")
        self.assertIn(b"Cache-Control: no-store", head)
        return int(head.split()[1]), data, seen

    def test_pair_and_read(self):
        now = (datetime.datetime.now(p.UTC) - p.EPOCH) // p.MS
        wanted, secret = p.read_code(p.make_code(self.certificate, self.server.new_secret(now)))
        body = lib.canonical({"format": "pair", "version": "0.1", "secret": secret, "client": "Test"})
        status, data, pin = self.ask("POST", "/v1/pair", lambda seen: p.prefix(seen) == wanted, body=body)
        self.assertEqual((status, pin), (200, self.certificate))
        bearer = f"Authorization: Bearer {p.read(data)['token']}\r\n"
        status, data, _ = self.ask("GET", "/v1/sensors", pin.__eq__, bearer)
        self.assertEqual((status, len(p.read(data)["sensors"])), (200, 2))
        self.assertEqual(self.ask("DELETE", "/v1/pair", pin.__eq__, bearer)[:2], (204, b""))
        self.assertEqual(self.ask("GET", "/v1/sensors", pin.__eq__, bearer)[0], 401)

    def test_an_impostor_never_hears_the_secret(self):
        now = (datetime.datetime.now(p.UTC) - p.EPOCH) // p.MS
        wanted, _ = p.read_code(p.make_code("0" * 64, self.server.new_secret(now)))
        with self.assertRaises(PermissionError):
            self.ask("POST", "/v1/pair", lambda seen: p.prefix(seen) == wanted, body=b"{}")
        self.assertEqual(self.server.pending[2], p.CODE_GUESSES)

    def test_a_long_body_is_refused(self):
        status, data, _ = self.ask("POST", "/v1/pair", lambda _: True, body=b" " * (p.MAX_BODY_BYTES + 1))
        self.assertEqual((status, p.read(data)["code"]), (400, "bad_request"))


    def test_a_stranger_gets_nothing(self):
        with unittest.mock.patch.object(p, "at_home", return_value=False):
            with socket.create_connection(self.listener.server_address, 10) as plain:
                self.assertEqual(plain.recv(1), b"")


class Home(unittest.TestCase):
    def test_who_is_at_home(self):
        for case in load("addresses.json"):
            with self.subTest(case["name"]):
                self.assertEqual(p.at_home(case["address"], case.get("interfaces", ())), case["at_home"])


class Page(unittest.TestCase):
    def test_the_examples_on_the_page_are_messages(self):
        blocks = re.findall(r"```json\n(.*?)```", (HERE.parent / "protocol.md").read_text("utf-8"), re.S)
        self.assertGreaterEqual(len(blocks), 6)
        for block in blocks:
            p.check(lib.loads(block))


if __name__ == "__main__":
    unittest.main()
