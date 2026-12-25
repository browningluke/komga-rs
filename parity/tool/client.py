"""A plain HTTP client: no redirects, no decoding, all headers kept."""

import base64
import http.client
import json
import posixpath
import re
import threading
import time
import uuid
from dataclasses import dataclass, field

PORT = 25600
USERS = {
    # name: (email, password, creation request without email and password)
    "admin": ("admin@example.org", "admin password", None),
    "user": ("user@example.org", "user pässword", {"roles": ["FILE_DOWNLOAD", "PAGE_STREAMING"]}),
    "library": ("library@example.org", "library password", {"roles": ["FILE_DOWNLOAD", "PAGE_STREAMING"], "sharedLibraries": {"all": False, "libraryIds": ["{lib.comics}", "{lib.ebooks}"]}}),
    "age": ("age@example.org", "age password", {"roles": ["FILE_DOWNLOAD", "PAGE_STREAMING"], "ageRestriction": {"age": 13, "restriction": "ALLOW_ONLY"}}),
    "exclude": ("exclude@example.org", "exclude password", {"roles": ["PAGE_STREAMING"], "ageRestriction": {"age": 17, "restriction": "EXCLUDE"}, "labelsExclude": ["grim"]}),
    "labels": ("labels@example.org", "labels password", {"roles": ["FILE_DOWNLOAD"], "labelsAllow": ["family", "kids"], "labelsExclude": ["grim"]}),
    "norole": ("norole@example.org", "norole password", {"roles": []}),
    "kobo": ("kobo@example.org", "kobo password", {"roles": ["KOBO_SYNC", "FILE_DOWNLOAD"]}),
    "doomed": ("doomed@example.org", "doomed password", {"roles": ["PAGE_STREAMING"]}),  # deleted by a sequence
    "koreader": ("koreader@example.org", "koreader password", {"roles": ["KOREADER_SYNC"]}),
}  # fmt: skip


@dataclass
class Response:
    status: int
    headers: list = field(default_factory=list)
    body: bytes = b""

    def header(self, name, default=None):
        return next((v for k, v in self.headers if k.lower() == name.lower()), default)

    def json(self):
        return json.loads(self.body)


class Client:
    def __init__(self, host, port=PORT):
        self.host, self.port = host, port
        self.local = threading.local()
        self.sessions = {}
        self.lock = threading.Lock()
        self.found = None
        self.keys = {}  # name of the user: API key

    def send(self, method, path, headers=None, body=None, stream=False, timeout=60):
        """`path` is sent as it is, encoded as UTF-8. With `stream`, only the start of the body is read."""
        for attempt in (1, 2):
            connection = getattr(self.local, "connection", None)
            if connection is None or stream:
                connection = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
                connection._validate_path = lambda url: None
                connection._encode_request = lambda request: request.encode("utf-8")
            try:
                connection.putrequest(method, path, skip_accept_encoding=True, skip_host=True)
                # the same for all servers, because responses have links
                connection.putheader("Host", (headers or {}).get("Host", f"server:{self.port}"))
                for name, value in (headers or {}).items():
                    if name == "Host":
                        continue
                    connection.putheader(name, value)
                if body is not None or method in ("POST", "PUT", "PATCH"):
                    connection.putheader("Content-Length", str(len(body or b"")))
                connection.endheaders(body)
                response = connection.getresponse()
                if stream:
                    result = Response(response.status, response.getheaders(), b"" if response.status == 200 else response.read())
                    connection.close()
                    return result
                result = Response(response.status, response.getheaders(), response.read())
                self.local.connection = None if response.will_close else connection
                return result
            except (http.client.HTTPException, ConnectionError, TimeoutError) as e:
                connection.close()
                self.local.connection = None
                if attempt == 2 or isinstance(e, TimeoutError):
                    return Response(0, [], f"{type(e).__name__}: {e}".encode())

    def auth(self, user):
        """Headers for: a user name (session cookie), basic:USER, key:USER, koreader:USER, token:USER, bad:USER, or anon."""
        kind, _, name = user.rpartition(":")
        if name == "anon":
            return {}
        if kind == "bad":
            return {"Authorization": "Basic " + base64.b64encode(f"{USERS[name][0]}:wrong".encode()).decode()}
        if kind == "key":
            return {"X-API-Key": self.keys[name]}
        if kind == "koreader":
            return {"X-Auth-User": self.keys[name], "X-Auth-Key": "unused"}
        if kind == "basic":
            return basic(name)
        with self.lock:
            if name not in self.sessions:
                response = self.send("GET", "/api/v2/users/me", {**basic(name), "User-Agent": "parity"})
                cookie = response.header("Set-Cookie", "")
                if response.status != 200 or "=" not in cookie:
                    raise SystemExit(f"{self.host}: login of {name} failed: {response.status} {response.headers} {response.body[:300]}")
                self.sessions[name] = cookie.split(";")[0].split("=", 1)[1]
        if kind == "token":
            return {"X-Auth-Token": self.sessions[name]}
        return {"Cookie": f"KOMGA-SESSION={self.sessions[name]}"}

    def call(self, user, method, path, body=None, expect=(200, 201, 202, 204)):
        """For preparing data: JSON in and out, fails on errors."""
        headers = {**self.auth(user), "Content-Type": "application/json"}
        response = self.send(method, path, headers, None if body is None else json.dumps(body).encode())
        if response.status not in expect:
            raise SystemExit(f"{method} {path}: {response.status} {response.body[:500]}")
        return json.loads(response.body) if response.body else None

    def assets(self):
        """Paths of the static files, whose names have a hash: found from the pages."""
        if self.found is None:
            pages = b"".join(self.send("GET", p).body for p in ("/classic", "/next"))
            paths = {p.decode() for p in re.findall(rb"(?:css|js|assets|img|fonts)/[\w.~-]+\.\w+", pages)}
            for sheet in [p for p in sorted(paths) if p.endswith(".css")]:
                folder = sheet.split("/")[0]
                for name in re.findall(rb"url\([\x27\"]?([^)\x27\"?#]+)", self.send("GET", f"/{sheet}").body):
                    if not name.startswith(b"data:"):
                        paths.add(posixpath.normpath(posixpath.join(folder, name.decode())).lstrip("/"))
            self.found = sorted(paths)
        return self.found

    def wait_ready(self, base="", seconds=180):
        end = time.time() + seconds
        while time.time() < end:
            if self.send("GET", f"{base}/api/v1/claim", timeout=5).status == 200:
                return
            time.sleep(0.5)
        raise SystemExit(f"{self.host} did not start")


def basic(name):
    email, password, _ = USERS[name]
    return {"Authorization": "Basic " + base64.b64encode(f"{email}:{password}".encode()).decode()}


def multipart(files, fields=None):
    """files: {field: (file name, content type, bytes)}; returns the content type and the body."""
    boundary = "parity" + uuid.uuid5(uuid.NAMESPACE_URL, repr(sorted(files))).hex
    out = b""
    for name, value in (fields or {}).items():
        out += f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'.encode()
    for name, (filename, type, data) in files.items():
        out += f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"; filename="{filename}"\r\nContent-Type: {type}\r\n\r\n'.encode() + data + b"\r\n"
    return f"multipart/form-data; boundary={boundary}", out + f"--{boundary}--\r\n".encode()
