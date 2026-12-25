"""Measures one server. Started by bench/run, once for each phase; the results are collected in a file."""

import argparse
import json
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

from tool.client import USERS, Client
from tool.db import Database

CLIENTS = 4
WARM_UP, SECONDS = 6, 10  # for each kind of request
QUIET = 1.0  # CPUs which other processes may use during a measure
PATIENCE = 120  # seconds to wait for such moments, in total for each phase


class Others:
    """How many CPUs everything else uses at the same time: another build on the machine makes all results worse."""

    def __init__(self, *groups):
        self.all, self.groups, self.start = Group(None), [Group("self"), *groups], time.time()
        self.before = self.busy()

    def busy(self):
        return self.all.cpu() - sum(g.cpu() for g in self.groups if g)

    def cpus(self):
        return (self.busy() - self.before) / (time.time() - self.start)

    @classmethod
    def wait_quiet(cls, *groups):
        """Waits for a moment when nothing else needs much CPU, but not forever."""
        global PATIENCE
        while PATIENCE > 0:
            now = cls(*groups)
            time.sleep(2)
            PATIENCE -= 2
            if now.cpus() <= QUIET:
                return


class Group:
    """The control group of a container: what the kernel counts for all its processes."""

    def __init__(self, id):
        root = Path("/sys/fs/cgroup")
        if id == "self":
            self.path = root / Path("/proc/self/cgroup").read_text().split("::")[1].strip().lstrip("/")
        elif id:
            self.path = next(root.glob(f"**/*{id}*/memory.current")).parent
        else:  # the whole machine
            self.path = root

    def number(self, file, key):
        return next(int(line.split()[1]) for line in (self.path / file).read_text().splitlines() if line.split()[0] == key)

    def cpu(self):
        return self.number("cpu.stat", "usage_usec") / 1e6

    def memory(self):
        """In MB. `used` is anonymous memory, which can't be given back. `total` adds the page cache and the memory of the kernel."""
        return {"used": self.number("memory.stat", "anon") / 2**20, "total": int((self.path / "memory.current").read_text()) / 2**20}

    def average(self, seconds=5):
        samples = []
        end = time.time() + seconds
        while time.time() < end:
            samples.append(self.memory())
            time.sleep(0.25)
        return {k: sum(s[k] for s in samples) / len(samples) for k in samples[0]}


def ready(args):
    """Seconds between the start of the container and the first answer. Started before the server."""
    global PATIENCE
    PATIENCE = 20
    server = Client(args.server)
    Others.wait_quiet()
    print("polling", flush=True)
    end = time.time() + 180
    while time.time() < end:
        try:
            if server.send("GET", "/api/v1/claim", timeout=5).status == 200:
                print(time.time())
                return
        except OSError:  # the name is not known yet
            pass
        time.sleep(0.005)
    raise SystemExit("the server did not start")


def queue_empty(db, group, started, idle=2.0):
    """Waits until the task queue is empty, and samples the memory. Tasks add others before they finish."""
    samples, quiet = [], None
    while quiet is None or time.time() - quiet < idle:
        try:
            pending = db.pending_tasks()
        except Exception as e:
            if "locked" not in str(e):
                raise
            pending = 1
        now = time.time()
        if pending:
            quiet = None
        elif quiet is None:
            quiet, cpu = now, group.cpu()
        if not samples or now - samples[-1][0] >= 0.1:
            samples.append((now, group.memory()))
        if now - started > 3600:
            raise SystemExit("the tasks did not finish in an hour")
        time.sleep(0.01)
    during = [m for at, m in samples if at <= quiet] or [samples[0][1]]
    memory = {f"{kind}_{name}": f(m[kind] for m in during) for kind in ("used", "total") for name, f in (("peak", max), ("average", lambda v: (lambda x: sum(x) / len(x))(list(v))))}
    return {"seconds": quiet - started, "cpu": cpu, **memory}


def scan(args, group):
    server, db = Client(args.server), Database("left")
    server.send("POST", "/api/v1/claim", {"X-Komga-Email": USERS["admin"][0], "X-Komga-Password": USERS["admin"][1]})
    server.auth("admin")
    database = Group(args.pg) if args.pg else None
    results = {}
    Others.wait_quiet(group, database)
    others = Others(group, database)
    before, pg_before, start = group.cpu(), database and database.cpu(), time.time()
    library = server.call("admin", "POST", "/api/v1/libraries", {"name": "Bench", "root": "/books/comics" if args.library == "bench" else "/books"})
    first = queue_empty(db, group, start)
    first["cpu"] -= before
    if database:
        first["cpu_database"] = database.cpu() - pg_before
    first["others"] = others.cpus()
    results["first_scan"] = first
    results["books"] = server.call("admin", "GET", "/api/v1/books?size=1")["totalElements"]
    time.sleep(args.rest)
    results["memory_after_scan"] = group.average()
    again = []
    for _ in range(10):
        before, start = group.cpu(), time.time()
        server.call("admin", "POST", f"/api/v1/libraries/{library['id']}/scan")
        one = queue_empty(db, group, start, idle=1.0)
        again.append({"seconds": one["seconds"], "cpu": one["cpu"] - before})
    results["second_scan"] = again
    return results


def requests(server):
    """The requests of each kind: method, path, body. The first ones are what the legacy interface sends for its home page."""

    def get(path):
        return server.call("admin", "GET", path)["content"]

    def books(profile):
        found = server.call("admin", "POST", "/api/v1/books/list?size=200&sort=metadata.title,asc", {"condition": {"mediaProfile": {"operator": "is", "value": profile}}})["content"]
        # the small library has broken files, and image formats which the original can't resize (HEIC)
        return [b for b in found if not any(folder in b["url"] for folder in ("/Broken/", "/Formats/")) and b["media"]["status"] == "READY" and b["media"]["pagesCount"] > 1]

    library = server.call("admin", "GET", "/api/v1/libraries")[0]["id"]
    comics, pdfs = books("DIVINA")[:100], books("PDF")[:20]
    series = get("/api/v1/series?size=100&sort=metadata.titleSort,asc")
    for i, book in enumerate(comics[:20]):
        server.call("admin", "PATCH", f"/api/v1/books/{book['id']}/read-progress", {"completed": True} if i % 2 else {"page": 1})
    any_library = {"anyOf": [{"libraryId": {"operator": "is", "value": library}}]}

    def by_status(status):
        return {"condition": {"allOf": [any_library, {"readStatus": {"operator": "is", "value": status}}]}}

    words = sorted({w.lower() for s in series for w in s["metadata"]["title"].split() if w.isalpha()})[:40]
    return {
        "Home page lists": [
            ("POST", "/api/v1/books/list?sort=readProgress.readDate%2Cdesc", by_status("IN_PROGRESS")),
            ("GET", f"/api/v1/books/ondeck?library_id={library}", None),
            ("POST", "/api/v1/books/list?sort=createdDate%2Cdesc", {"condition": any_library}),
            ("POST", "/api/v1/books/list?sort=metadata.releaseDate%2Cdesc", {"condition": any_library}),
            ("GET", f"/api/v1/series/new?library_id={library}&oneshot=false", None),
            ("GET", f"/api/v1/series/updated?library_id={library}&oneshot=false", None),
            ("POST", "/api/v1/books/list?sort=readProgress.readDate%2Cdesc", by_status("READ")),
        ],
        "Series list": [("POST", f"/api/v1/series/list?page={p}&size=20&sort=metadata.titleSort%2Casc", {"condition": any_library}) for p in range(max(1, len(series) // 20))],
        "Full text search": [("POST", "/api/v1/series/list?size=20", {"fullTextSearch": w}) for w in words],
        "Book details": [("GET", f"/api/v1/books/{b['id']}", None) for b in comics],
        "Page of a CBZ": [("GET", f"/api/v1/books/{b['id']}/pages/{p}", None) for b in comics for p in (1, 2)],
        "Page as a thumbnail": [("GET", f"/api/v1/books/{b['id']}/pages/{p}/thumbnail", None) for b in comics for p in (1, 2)],
        "Page of a PDF": [("GET", f"/api/v1/books/{b['id']}/pages/{p}", None) for b in pdfs for p in range(1, b["media"]["pagesCount"] + 1)],
        "OPDS feed": [("GET", f"/opds/v1.2/series/{s['id']}", None) for s in series[:50]],
    }


def load(args, group):
    server = Client(args.server)
    server.auth("admin")
    token = server.sessions["admin"]
    results = {}

    def run(name, seconds):
        command = ["wrk", f"-t{CLIENTS}", f"-c{CLIENTS}", f"-d{seconds}s", "--timeout", "30s", "-s", "/bench/load.lua", f"http://{args.server}:25600", "--", f"/tmp/{name}", token]
        out = subprocess.run(command, capture_output=True, text=True, check=True).stdout
        return json.loads(next(line for line in out.splitlines() if line.startswith("JSON"))[4:])

    kinds = requests(server)
    for name, entries in kinds.items():
        answers = {f"{m} {p}": server.send(m, p, {**server.auth("admin"), "Content-Type": "application/json"}, json.dumps(b).encode() if b else None).status for m, p, b in entries}
        if failed := {k: v for k, v in answers.items() if v != 200}:
            raise SystemExit(f"{name}: {len(failed)} of {len(entries)} requests don't work: {dict(list(failed.items())[:5])}")
        Path(f"/tmp/{name}").write_text("".join(f"{m}\t{p}\t{json.dumps(b) if b else ''}\n" for m, p, b in entries))
        run(name, WARM_UP)  # all of them before the first measure: Java compiles what is used often
    for name in kinds:
        # slow ones need more time for a stable median
        seconds = SECONDS if run(name, WARM_UP)["requests"] > 200 else SECONDS * 3
        tries = []
        while len(tries) < 2 and (not tries or tries[-1][0] > QUIET):
            Others.wait_quiet(group)
            others, before = Others(group), group.cpu()
            one = run(name, seconds)
            tries.append((others.cpus(), group.cpu() - before, one))
        # speed depends on what else runs: keep the one which was disturbed least
        disturbed, cpu, one = min(tries, key=lambda t: t[0])
        # the original runs out of memory for some PDF pages, and can drop a few connections: this belongs in the results
        errors = one["failed"] + one["refused"]
        if errors > one["requests"] * 0.1:
            raise SystemExit(f"{name}: of {one['requests']} requests, {one['failed']} had no answer, and {one['refused']} an error status")
        results[name] = {"median_ms": one["median_ms"], "p95_ms": one["p95_ms"], "per_second": one["requests"] / one["seconds"], "others": disturbed, "cpu_ms": cpu * 1000 / one["requests"], "bytes": one["bytes"] / one["requests"], "refused_percent": 100 * errors / one["requests"]}
    results = {"requests": results, "memory_after_load": group.average()}
    time.sleep(args.rest)
    results["memory_after_load_and_rest"] = group.average()
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("phase", choices=["ready", "started", "idle", "scan", "load"])
    parser.add_argument("--server", required=True)
    parser.add_argument("--id", help="of the container")
    parser.add_argument("--pg", help="id of the container of the database")
    parser.add_argument("--results", type=Path)
    parser.add_argument("--name", help="name of the result")
    parser.add_argument("--library")
    parser.add_argument("--rest", type=int)
    parser.add_argument("--times", nargs=2, help="start of the container, first answer")
    args = parser.parse_args()
    if args.phase == "ready":
        return ready(args)
    if args.phase == "started":
        start = datetime.fromisoformat(args.times[0].replace("Z", "+00:00")).timestamp()
        value = {"seconds": float(args.times[1]) - start}
    elif args.phase == "idle":
        time.sleep(args.rest)
        value = Group(args.id).average()
    else:
        value = {"scan": scan, "load": load}[args.phase](args, Group(args.id))
    results = json.loads(args.results.read_text()) if args.results.exists() else {}
    results.setdefault(args.name or args.phase, []).append(value)
    args.results.write_text(json.dumps(results, indent=1))


if __name__ == "__main__":
    sys.exit(main())
