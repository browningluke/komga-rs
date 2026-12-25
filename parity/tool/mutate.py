"""Alters responses, to check that the comparison finds it. Each kind of change is used on many requests."""

import io
import json
import re
from collections import Counter

from PIL import Image, ImageOps

from .client import Response
from .compare import GENERATED


class Mutator:
    def __init__(self):
        self.done = {}

    def alter(self, request, response):
        name = f"{request['method']} {request['path']} {request['body']} {request['user']} {request['headers']}"
        changes = [c for c in CHANGES if not (c is last_byte and GENERATED.search(request["path"]))]
        if "header set-cookie" in request.get("ignore", []):
            changes.remove(header_removed)
        first = sum(name.encode()) % len(changes)
        for change in changes[first:] + changes[:first]:
            result = change(response)
            if result:
                self.done[id(request)] = change.__name__
                return result
        return response

    def verdict(self, results):
        total, missed = Counter(), []
        for request, _, diffs in results:
            change = self.done[id(request)]
            total[change] += 1
            if not diffs:
                missed.append(f"{change}: {request['user']} {request['method']} {request['path']}")
        print("changes made:", dict(total))
        print(f"not found: {len(missed)}", *missed[:20], sep="\n  ")
        unused = {c.__name__ for c in CHANGES} - set(total)
        if unused:
            print("never possible:", unused)
        return 1 if missed else 0


def with_body(response, body):
    return Response(response.status, response.headers, body)


def json_text(pattern, replacement):
    def change(response):
        if "json" in (response.header("Content-Type") or ""):
            text, count = re.subn(pattern, replacement, response.body.decode(), count=1)
            if count and text.encode() != response.body:
                return with_body(response, text.encode())

    return change


def named(name, function):
    function.__name__ = name
    return function


def header_removed(response):
    names = [k for k, _ in response.headers if k.lower() not in ("date", "transfer-encoding", "content-length", "connection", "keep-alive")]
    if names:
        gone = names[len(response.body) % len(names)]
        return Response(response.status, [(k, v) for k, v in response.headers if k != gone], response.body)


def status(response):
    return Response(202 if response.status != 202 else 200, response.headers, response.body)


def key_order(response):
    if "json" in (response.header("Content-Type") or ""):
        value = json.loads(response.body)
        if isinstance(value, dict) and len(value) > 1:
            return with_body(response, json.dumps(dict(reversed(value.items()))).encode())


def item_order(response):
    if "json" in (response.header("Content-Type") or "") and response.body:
        value = json.loads(response.body)
        items = value.get("content") if isinstance(value, dict) else value
        if isinstance(items, list) and len(items) > 1 and items[0] != items[1]:
            items[0], items[1] = items[1], items[0]
            return with_body(response, json.dumps(value).encode())


def image_inverted(response):
    if (response.header("Content-Type") or "").startswith("image/") and response.body:
        try:
            image = Image.open(io.BytesIO(response.body))
            out = io.BytesIO()
            ImageOps.invert(image.convert("RGB")).save(out, image.format)
        except Exception:
            return None
        return with_body(response, out.getvalue())


def image_size(response):
    if (response.header("Content-Type") or "").startswith("image/") and response.body:
        try:
            image = Image.open(io.BytesIO(response.body))
            out = io.BytesIO()
            image.resize((image.width + 1, image.height)).save(out, image.format)
        except Exception:
            return None
        return with_body(response, out.getvalue())


def last_byte(response):
    if response.body and not (response.header("Content-Type") or "").startswith("image/"):
        return with_body(response, response.body[:-1] + bytes([response.body[-1] ^ 1]))


def xml_attribute(response):
    if "xml" in (response.header("Content-Type") or ""):
        text, count = re.subn(rb'(href|type|rel)="', rb'\1="x', response.body, count=1)
        if count:
            return with_body(response, text)


CHANGES = [
    status, header_removed, key_order, item_order, image_inverted, image_size, last_byte, xml_attribute,
    named("number_as_string", json_text(r":(\d+)([,}])", r':"\1"\2')),
    named("float_as_integer", json_text(r":(\d+)\.0([,}])", r":\1\2")),
    named("null_removed", json_text(r'"\w+":null,', "")),
    named("text_changed", json_text(r':"(\w)', r':"~\1')),
    named("date_format", json_text(r"(\d\d:\d\d:\d\d)Z", r"\1.000Z")),
    named("boolean_changed", json_text(r":true", ":false")),
]  # fmt: skip


class Altered:
    """The rows of a database with one deliberate change."""

    def __init__(self, db, table, change):
        self.db, self.table, self.change = db, table, change
        self.tables = db.tables

    def rows(self, table):
        rows = self.db.rows(table)
        return self.change(rows) if table == self.table else rows


def damage(databases, comparator):
    """Changes every column of every table, one at a time: each change must be found."""
    from .compare import DATE, TSID
    from .report import Report
    from .tables import IGNORED_TABLES, SHAPES, compare_tables

    left, right = databases
    done, missed = Counter(), []

    def check(kind, table, change, where):
        report = Report("unused")
        compare_tables(left, Altered(right, table, change), comparator, report, only=[table])
        done[kind] += 1
        if not report.failures:
            missed.append(f"{kind}: {where}")

    for table in right.tables():
        rows = right.rows(table)
        if table in IGNORED_TABLES or not rows:
            continue
        middle = len(rows) // 2
        check("row removed", table, lambda r: r[:middle] + r[middle + 1:], table)
        check("row added", table, lambda r: r + [r[middle]], table)
        for column in rows[0]:
            at = next((i for i, r in enumerate(rows) if r[column] not in (None, "", b"")), None)
            if at is None or any(key[:2] == (table, column) for key in SHAPES):
                continue
            value = rows[at][column]
            if isinstance(value, str) and TSID.fullmatch(value):
                changes = {"id changed": "0" * 13}
            elif isinstance(value, str) and DATE.fullmatch(value):
                changes = {"date moved": "2001-02-03" + value[10:], "date written differently": value.replace(" ", "T") + "Z"}
            elif isinstance(value, str):
                changes = {"text changed": value + "x", "text removed": None}
            elif isinstance(value, bytes):
                changes = {"bytes changed": b"\x00" + value[1:]}
            else:
                changes = {"number changed": value + 1, "type changed": str(value)}
            for kind, new in changes.items():
                check(kind, table, lambda r, new=new: [*r[:at], {**r[at], column: new}, *r[at + 1:]], f"{table}.{column}")
    print("changes made:", dict(done))
    print(f"not found: {len(missed)}", *missed, sep="\n  ")
    return 1 if missed else 0
