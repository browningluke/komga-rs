"""Both servers scan the same files from nothing, then their databases are compared."""

import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor

from .client import USERS, Client
from .compare import Comparator, Ids
from .db import Database
from .mutate import damage
from .read import arguments, run_start
from .report import Report
from .setup import LIBRARIES, library_request
from .tables import compare_tables


def scan(host, side):
    client = Client(host)
    client.wait_ready()
    client.send("POST", "/api/v1/claim", {"X-Komga-Email": USERS["admin"][0], "X-Komga-Password": USERS["admin"][1]})
    db = Database(side)
    began = time.time()
    # one at a time: tasks of different libraries would run in another order
    for name in LIBRARIES:
        client.call("admin", "POST", "/api/v1/libraries", library_request(name))
        time.sleep(0.5)
        db.wait_idle(settle=1.5)
    seconds = time.time() - began - 2 * len(LIBRARIES)
    # another scan must not change anything
    for library in client.call("admin", "GET", "/api/v1/libraries"):
        client.call("admin", "POST", f"/api/v1/libraries/{library['id']}/scan?deep=true")
        db.wait_idle(settle=1)
    return db, seconds


def main():
    options = arguments()
    since = run_start()
    with ThreadPoolExecutor() as pool:
        (left, a), (right, b) = pool.map(scan, (options.left, options.right), ("left", "right"))
    comparator = Comparator(since, Ids())
    if options.mutate:
        compare_tables(left, right, comparator, Report("unused"))
        sys.exit(damage([left, right], comparator))
    report = Report(f"scan-{options.db}")
    compare_tables(left, right, comparator, report)
    report.notes.append(f"time to scan: {a:.1f} s left, {b:.1f} s right")
    sys.exit(report.finish())


if __name__ == "__main__":
    main()
