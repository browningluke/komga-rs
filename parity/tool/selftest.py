"""Checks of the comparison itself, without servers."""

import datetime
import io
import json
import unittest
import zipfile

from .client import Response
from .compare import Comparator, Ids
from .library import page
from .report import Report
from .tables import compare_rows

NOW = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None, microsecond=123000)
SINCE = (NOW - datetime.timedelta(minutes=1)).isoformat()
A, B, C, D = "0SMWS04TZ1MQQ", "0SMWS04TZ1MQR", "0SMWS04TZ1MQS", "0SMWS04TZ1MQT"


def response(body, type="application/json", status=200, **headers):
    data = body if isinstance(body, bytes) else body.encode() if isinstance(body, str) else json.dumps(body).encode()
    return Response(status, [("Content-Type", type), *((k.replace("_", "-"), v) for k, v in headers.items())], data)


class Compare(unittest.TestCase):
    def setUp(self):
        self.comparator = Comparator(SINCE, Ids())

    def kinds(self, a, b, **options):
        return [d.kind for d in self.comparator.responses(a, b, options)]

    def test_json(self):
        for a, b, kinds in [
            ('{"a":1}', '{"a":1}', []),
            ('{"a":1}', '{"a":1.0}', ["value"]),
            ('{"a":1}', '{"a":"1"}', ["type"]),
            ('{"a":null}', "{}", ["missing"]),
            ("{}", '{"a":null}', ["extra"]),
            ('{"a":1,"b":2}', '{"b":2,"a":1}', ["order"]),
            ('{"a":1}', '{"a": 1}', ["json text"]),
            ("[1,2]", "[2,1]", ["item order"]),
            ("[1,2]", "[1]", ["length"]),
            ("[1,2]", "[1,3]", ["value"]),
            ("{}", "nope", ["invalid body"]),
        ]:
            self.assertEqual(self.kinds(response(a), response(b)), kinds, (a, b))
        self.assertEqual(self.kinds(response("[1,2]"), response("[2,1]"), unordered=["$"]), [])

    def test_unordered_with_recent_dates(self):
        def items(*names):
            times = [(NOW + datetime.timedelta(milliseconds=i)).isoformat() + "Z" for i in range(len(names))]
            return response([{"a": t, "name": n} for t, n in zip(times, names)])

        self.assertEqual(self.kinds(items("x", "y", "z"), items("z", "x", "y"), unordered=["$"]), [])
        self.assertEqual(self.kinds(items("x", "y"), items("y", "w"), unordered=["$"]), ["value"])

    def test_dates(self):
        def dates(a, b):
            return self.kinds(response({"d": a}), response({"d": b}))

        later = NOW + datetime.timedelta(seconds=2)
        self.assertEqual(dates(NOW.isoformat() + "Z", later.isoformat() + "Z"), [])
        self.assertEqual(dates(NOW.isoformat() + "Z", later.isoformat()), ["value"])
        self.assertEqual(dates(NOW.isoformat() + "Z", later.isoformat() + "+00:00"), ["value"])
        self.assertEqual(dates(NOW.isoformat(), later.isoformat(" ")), ["value"])
        self.assertEqual(dates("2020-01-01T00:00:00Z", "2020-01-01T00:00:01Z"), ["value"])
        self.assertEqual(dates(NOW.isoformat() + "Z", "2020-01-01T00:00:01Z"), ["value"])
        # written in the timezone of the server instead of UTC
        self.assertEqual(dates(NOW.isoformat(), (NOW - datetime.timedelta(hours=5)).isoformat()), ["value"])

    def test_ids(self):
        self.comparator.ids.known = {D}
        self.assertEqual(self.kinds(response({"id": A}), response({"id": B})), [])
        self.assertEqual(self.kinds(response({"url": f"/books/{A}/x"}), response({"url": f"/books/{B}/x"})), [])
        self.assertEqual(self.kinds(response({"id": A}), response({"id": C})), ["value"])
        self.assertEqual(self.kinds(response({"id": C}), response({"id": B})), ["value"])
        self.assertEqual(self.kinds(response({"id": D}), response({"id": C})), ["value"])

    def test_headers(self):
        def headers(a, b):
            return [f"{d.kind} {d.where}" for d in self.comparator.responses(response("{}", **a), response("{}", **b))]

        self.assertEqual(headers({"Vary": "Origin, Accept"}, {"Vary": "accept,origin"}), [])
        self.assertEqual(headers({"Vary": "Origin"}, {}), ["header vary"])
        self.assertEqual(headers({"Date": "a"}, {}), [])
        self.assertEqual(headers({"Set_Cookie": "S=1; Path=/; HttpOnly"}, {"Set_Cookie": "S=2; HttpOnly; Path=/"}), [])
        self.assertEqual(headers({"Set_Cookie": "S=1; Path=/; HttpOnly"}, {"Set_Cookie": "S=2; Path=/"}), ["header set-cookie"])
        self.assertEqual(headers({"ETag": '"01"'}, {"ETag": '"02"'}), ["header etag"])
        other = self.comparator.responses(response('{"a":1}', ETag='"01"'), response('{"a":2}', ETag='W/"02"'))
        self.assertEqual([d.kind for d in other], ["header", "value"])
        self.assertEqual(self.kinds(response("", status=200), response("", status=204)), ["status"])

    def test_static_files(self):
        a, b = [response("x", "text/css", Last_Modified=d) for d in ("Fri, 25 Dec 2026 09:13:49 GMT", "Mon, 01 Jan 2024 00:00:00 GMT")]
        self.assertEqual(self.kinds(a, b, path="/css/app.css"), [])
        self.assertEqual(self.kinds(a, b, path="/api/v1/books/x/pages/1"), ["header"])
        self.assertEqual(self.kinds(a, response("x", "text/css"), path="/css/app.css"), ["header"])

    def test_xml(self):
        def xml(a, b):
            return self.kinds(response(a, "application/xml"), response(b, "application/xml"))

        self.assertEqual(xml('<a x="1" y="2"><b/></a>', '<a y="2" x="1">\n<b></b></a>'), [])
        self.assertEqual(xml('<a x="1"/>', '<a x="2"/>'), ["value"])
        self.assertEqual(xml("<a><b/><c/></a>", "<a><c/><b/></a>"), ["item order"])
        self.assertEqual(xml('<a xmlns="u"/>', "<a/>"), ["value"])

    def test_images(self):
        def images(a, b):
            return self.kinds(response(a, "image/jpeg"), response(b, "image/jpeg"))

        self.assertEqual(images(page("x"), page("x", quality=60)), [])
        self.assertEqual(images(page("x"), page("y")), ["image content"])
        self.assertEqual(images(page("x"), page("x", "png")), ["image format"])
        self.assertEqual(images(page("x"), page("x", size=(301, 450))), ["image size"])
        self.assertEqual(images(page("x"), page("x", mode="L")), ["image mode", "image content"])
        self.assertEqual(images(page("x"), b"nope"), ["image"])

    def test_archives(self):
        def zipped(*entries):
            out = io.BytesIO()
            with zipfile.ZipFile(out, "w") as z:
                for name, data in entries:
                    z.writestr(zipfile.ZipInfo(name, (2000 + len(entries), 1, 1, 0, 0, 0)), data)
            return response(out.getvalue(), "application/zip")

        made = {"path": "/api/v1/series/x/file"}
        self.assertEqual(self.kinds(zipped(("a", "1")), zipped(("a", "1")), **made), [])
        self.assertEqual(self.kinds(zipped(("a", "1")), zipped(("a", "2")), **made), ["zip content"])
        self.assertEqual(self.kinds(zipped(("a", "1")), zipped(("a", "1"), ("b", "1")), **made), ["zip entries"])

    def test_files_from_disk(self):
        file = b"PK\x05\x06" + bytes(18)
        self.assertEqual(self.kinds(response(file, "application/zip"), response(file[:-1] + b"\x01", "application/zip"), path="/api/v1/books/x/file"), ["bytes"])

    def test_rows(self):
        def rows(a, b, table="book"):
            report = Report("unused")
            compare_rows(table, a, b, self.comparator, report, "g", self.comparator.ids, set())
            return [d.kind for _, diffs, _ in report.failures["g"] for d in diffs]

        def book(id, url, **more):
            return {"id": id, "url": url, "deleted_date": None, "created_date": "2020-01-01 00:00:00", "file_last_modified": "2020-01-01 00:00:00", **more}

        self.assertEqual(rows([book(A, "x"), book(B, "y")], [book(D, "y"), book(C, "x")]), [])
        self.assertEqual(self.comparator.ids.right_of, {A: C, B: D})
        # the hash of a file only counts when the file was not written during the run
        recent = NOW.isoformat(" ")
        self.assertEqual(rows([book(A, "x", file_hash="aa")], [book(C, "x", file_hash="bb")]), ["value"])
        new = [book(i, "x", file_hash=h, file_last_modified=recent) for i, h in ((A, "aa"), (C, "bb"))]
        self.assertEqual(rows(new[:1], new[1:]), [])
        media = [{"book_id": A, "status": "READY"}], [{"book_id": C, "status": "READY"}]
        self.assertEqual(rows(*media, "media"), [])
        self.assertEqual(rows(media[0], [{"book_id": C, "status": "ERROR"}], "media"), ["value"])
        self.assertEqual(sorted(rows(media[0], [{"book_id": D, "status": "READY"}], "media")), ["extra row", "missing row"])


if __name__ == "__main__":
    unittest.main()
