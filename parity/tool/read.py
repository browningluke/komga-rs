"""Sends the same requests to two servers which have the same data."""

import argparse
import json
import os
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from .client import Client
from .compare import Comparator, Ids
from .corpus import NAME, Names, escape, fill, requests
from .db import Database
from .mutate import Mutator
from .report import Report
from .tables import snapshot_ids


def arguments():
    parser = argparse.ArgumentParser()
    parser.add_argument("--left"), parser.add_argument("--right"), parser.add_argument("--db")
    parser.add_argument("--filter", action="append", default=[])
    parser.add_argument("--mutate", action="store_true")
    parser.add_argument("--save-ids", action="store_true")
    parser.add_argument("--rollback", action="store_true")
    return parser.parse_args()


def run_start():
    """In UTC, before the files of the run were made."""
    return os.environ["PARITY_SINCE"]


def start(options):
    """Clients for both sides, once the servers are ready and logged in."""
    clients = [Client(options.left), Client(options.right)]
    with ThreadPoolExecutor() as pool:
        list(pool.map(Client.wait_ready, clients))
    keys = json.loads(Path("/snap/state.json").read_text())["keys"]
    for client in clients:
        client.keys = keys
    return clients


def send(client, request, names):
    headers = {"User-Agent": "parity", **client.auth(request["user"])}
    body = request["body"]
    if body is not None:
        body = fill(body, names).encode()
        headers["Content-Type"] = request.get("type", "application/json")
    headers |= {k: fill(v, names) for k, v in request["headers"].items()}
    path = fill(request["path"], names)
    response = client.send(request["method"], escape(path), headers, body, stream=request.get("stream", False))
    if request.get("etag"):  # send again with the ETag of the first response
        response = client.send(request["method"], escape(path), {**headers, "If-None-Match": response.header("ETag", '"none"')}, body)
    return response


def main():
    options = arguments()
    since = run_start()
    if options.rollback:
        # dates of the run which made the data are recent too
        saved = json.loads(Path("/out/ids.json").read_text())
        since = saved["since"]
    clients = start(options)
    databases = [Database("left"), Database("right")]
    names = [Names(db.rows, client=client) for db, client in zip(databases, clients)]
    ids = Ids()
    ids.known = snapshot_ids(databases[0])
    if options.rollback:
        ids.known = set(saved["known"])
        for left, right in saved["pairs"]:
            ids.pair(left, right)
    comparator = Comparator(since, ids, key_order=not options.rollback)
    if not requests(options.filter):
        sys.exit("no case matches the filter")
    report = Report(f"{'rollback' if options.rollback else 'read'}-{options.db}")
    mutator = Mutator() if options.mutate else None

    todo = requests(options.filter)
    if options.rollback:
        todo = [r for r in todo if resolvable(r, names)]
    for request in todo:  # before the threads: this reads the databases
        for n in names:
            for text in (request["path"], request["body"] or "", *request["headers"].values()):
                fill(text, n)
    for user in {r["user"] for r in todo}:
        for client in clients:
            client.auth(user)

    def run(request):
        responses = [send(client, request, n) for client, n in zip(clients, names)]
        if [r.status for r in responses].count(500) == 1 and request["method"] == "GET":
            side = "left" if responses[0].status == 500 else "right"
            responses = [send(client, request, n) for client, n in zip(clients, names)]
            report.notes.append(f"asked again after a 500 of the {side} server: {request['user']}: GET {request['path']}")
        if mutator:
            responses[1] = mutator.alter(request, responses[1])
        return request, responses, comparator.responses(*responses, request)

    began = time.time()
    with ThreadPoolExecutor(6) as pool:
        results = list(pool.map(run, [r for r in todo if not r.get("serial")]))
    results += [run(r) for r in todo if r.get("serial")]
    statuses = {}
    for request, responses, diffs in results:
        title = f"{request['user']}: {request['method']} {request['path']}" + (f" {request['body'][:300]}" if request["body"] else "") + (f" {request['headers']}" if request["headers"] else "")
        report.add(request["op"], title, diffs, {"left": show(responses[0]), "right": show(responses[1])})
        statuses[responses[0].status] = statuses.get(responses[0].status, 0) + 1
        if responses[0].status in (0, 500):
            report.notes.append(f"status {responses[0].status} on the left: {title}")
    report.notes = sorted(set(report.notes))[:40]
    if not options.mutate:
        report.notes.append(f"statuses: {dict(sorted(statuses.items()))}, {time.time() - began:.0f} s")
        sys.exit(report.finish())
    sys.exit(mutator.verdict(results))


def resolvable(request, names):
    """After a rollback, what a sequence deleted is gone on both sides."""
    try:
        for n in names:
            for text in (request["path"], request["body"] or "", *request["headers"].values()):
                fill(text, n)
        return True
    except (KeyError, StopIteration, IndexError):
        return False


def show(response):
    return {"status": response.status, "headers": response.headers, "body": response.body[:4000].decode(errors="replace")}


if __name__ == "__main__":
    main()
