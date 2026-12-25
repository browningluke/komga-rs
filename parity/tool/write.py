"""Runs the same changes on two servers with the same data. Compares responses, events, then the databases."""

import json
import shutil
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from .client import multipart
from .compare import Comparator, Ids, canonical
from .corpus import Names, Operations, as_list, expand, load, template
from .db import Database
from .events import Listener, parse
from .mutate import damage
from .read import arguments, run_start, send, show, start
from .report import Report
from .tables import compare_tables, snapshot_ids


def main():
    options = arguments()
    since = run_start()
    clients = start(options)
    databases = [Database("left"), Database("right")]
    variables = [{}, {}]
    names = [Names(db.rows, v, client=c) for db, v, c in zip(databases, variables, clients)]
    ids = Ids()
    ids.known = snapshot_ids(databases[0])
    comparator = Comparator(since, ids)
    report = Report(f"write-{options.db}")
    operations = Operations()
    seen = set()
    listeners = {user: [Listener(c, user) for c in clients] for user in ("admin", "user")}
    pool = ThreadPoolExecutor(2)

    steps = [s for s in load("sequences", "step") if not options.filter or any(f in s[0] for f in options.filter)]
    if not steps:
        sys.exit("no sequence matches the filter")
    began, last = time.time(), None
    for file, step in steps:
        if last and file != last:
            checkpoint(last, comparator, report, databases, listeners, pool, seen)
        last = file
        if "remove" in step or "copy" in step:
            for run in ("left", "right"):
                change_files(step, Path("/books") / run)
            continue
        for action in expand(step["do"]):
            method, _, full = action.partition(" ")
            for user in step.get("users", [step.get("user", "admin")]):
                for body in step.get("bodies", [step.get("body")]):
                    request = {"method": method, "path": full, "user": user, "body": body, "headers": step.get("headers", {}), "type": step.get("type", "application/json")}
                    if "files" in step:
                        files = {k: (Path(f).name, step.get("filetype", "application/octet-stream"), Path("/library/books/client", f).read_bytes()) for k, f in step["files"].items()}
                        request["type"], request["bytes"] = multipart(files)
                    for n in names:
                        n.forget()
                    responses = list(pool.map(lambda x: perform(x[0], request, x[1]), zip(clients, names)))
                    diffs = comparator.responses(*responses, {**step, "path": full})
                    title = f"[{file}] {user}: {method} {full}" + (f" {body[:200]}" if body else "")
                    if "status" in step and responses[0].status not in as_list(step["status"]):
                        report.notes.append(f"unexpected status of the left server: {responses[0].status} {responses[0].body[:200]!r}, {title}")
                    elif "status" not in step and responses[0].status >= 400:
                        report.notes.append(f"the left server failed: {responses[0].status} {responses[0].body[:200]!r}, {title}")
                    report.add(template(method, full, operations), title, diffs, {"left": show(responses[0]), "right": show(responses[1])})
                    for name, key in step.get("save", {}).items():
                        for v, response in zip(variables, responses):
                            v[name] = save(response, key)
                    if step.get("wait", method != "GET"):
                        list(pool.map(lambda db: db.wait_idle(settle=step.get("settle", 0.15)), databases))
                    if "sleep" in step:
                        time.sleep(step["sleep"])
    checkpoint(last, comparator, report, databases, listeners, pool, seen)
    Path("/out/ids.json").write_text(json.dumps({"since": since, "known": sorted(ids.known), "pairs": list(ids.right_of.items()), "variables": variables}))
    if options.mutate:
        sys.exit(damage(databases, comparator))
    report.notes.append(f"{len(steps)} steps in {time.time() - began:.0f} s")
    sys.exit(report.finish())


def perform(client, request, names):
    if "bytes" in request:
        from .corpus import escape, fill

        headers = {"User-Agent": "parity", **client.auth(request["user"]), "Content-Type": request["type"]}
        return client.send(request["method"], escape(fill(request["path"], names)), headers, request["bytes"])
    return send(client, request, names)


def save(response, key):
    if key.startswith("header "):
        return response.header(key[7:], "")
    try:
        value = response.json()
        for part in key.split("."):
            value = value[int(part)] if part.isdigit() else value[part]
        return str(value)
    except (ValueError, KeyError, IndexError, TypeError):
        return "nothing-saved"


def checkpoint(file, comparator, report, databases, listeners, pool, seen):
    """After each file: the databases, and the events since the last one."""
    list(pool.map(lambda db: db.wait_idle(settle=0.6), databases))
    # rows of the database are matched first: they give the pairs of ids which are only in events
    compare_tables(*databases, comparator, report, f"[{file}] table", seen=seen)
    for user, pair in listeners.items():
        a, b = [parse(listener.take()) for listener in pair]
        # tasks run at the same time as requests, so the order between events isn't fixed
        a = [json.loads(comparator.ids.to_right(json.dumps(e))) for e in a]
        a, b = sorted(a, key=canonical), sorted(b, key=canonical)
        missing, extra = list(a), list(b)
        for event in a:
            if event in extra:
                extra.remove(event)
                missing.remove(event)
        report.add(f"[{file}] events", user, comparator.values(missing, extra, "events") if missing or extra else [])


def change_files(step, root):
    if "remove" in step:
        target = root / step["remove"]
        shutil.rmtree(target) if target.is_dir() else target.unlink()
    else:
        source, target = step["copy"]
        (root / target).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root / source, root / target)


if __name__ == "__main__":
    main()
