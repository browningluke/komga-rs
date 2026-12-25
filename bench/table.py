"""Prints the results of both servers as a Markdown table, and writes all of them as JSON."""

import json
import statistics
import sys
from pathlib import Path


def spread(values, digits):
    low, high = min(values), max(values)
    text = f"{statistics.median(values):.{digits}f}"
    return text if f"{low:.{digits}f}" == f"{high:.{digits}f}" else f"{text} ({low:.{digits}f}–{high:.{digits}f})"


def digits_for(values):
    middle = statistics.median(values)
    return 0 if middle >= 100 else 1 if middle >= 10 else 2


def main():
    name, left, left_size, right, right_size, conditions, rest = sys.argv[1:]
    sides = [json.loads(Path(f"/out/{name}-{side}.json").read_text()) for side in ("left", "right")]
    books = sides[0]["scan"][0]["books"]
    if books != sides[1]["scan"][0]["books"]:
        print(f"WARNING: the servers found {books} and {sides[1]['scan'][0]['books']} books")
    rows = [("Size of the image, MB", [int(left_size) / 1e6], [int(right_size) / 1e6])]

    def row(label, get):
        rows.append((label, *([v for v in get(side)] for side in sides)))

    def scans(key):
        return lambda side: [s["first_scan"][key] for s in side["scan"]]

    def memory(key, field="used"):
        return lambda side: [m[field] for m in side[key]]

    row("Start with an empty database, s", lambda side: [s["seconds"] for s in side["start_empty"]])
    row("Start with a full database, s", lambda side: [s["seconds"] for s in side["start_full"]])
    row(f"First scan of {books} books, s", scans("seconds"))
    row("First scan, CPU seconds", scans("cpu"))
    if "cpu_database" in sides[0]["scan"][0]["first_scan"]:
        row("First scan, CPU seconds of PostgreSQL", scans("cpu_database"))
    row("Scan without changes, s", lambda side: [a["seconds"] for s in side["scan"] for a in s["second_scan"]])
    row(f"Memory, {rest} s after the start, no books, MB", memory("memory_empty"))
    row(f"Memory, {rest} s after the start, MB", memory("memory_idle"))
    row("Memory during the first scan, average, MB", scans("used_average"))
    row("Memory during the first scan, peak, MB", scans("used_peak"))
    row("The same with the page cache, MB", scans("total_peak"))
    row(f"Memory, {rest} s after the scan, MB", lambda side: [s["memory_after_scan"]["used"] for s in side["scan"]])
    row("Memory after the requests, MB", lambda side: [s["memory_after_load"]["used"] for s in side["load"]])
    row(f"Memory, {rest} s after the requests, MB", lambda side: [s["memory_after_load_and_rest"]["used"] for s in side["load"]])
    for kind in sides[0]["load"][0]["requests"]:
        def values(key, kind=kind):
            return lambda side: [s["requests"][kind][key] for s in side["load"]]

        row(f"{kind}, median, ms", values("median_ms"))
        row(f"{kind}, 95 %, ms", values("p95_ms"))
        row(f"{kind}, requests per second", values("per_second"))
        row(f"{kind}, CPU time for each request, ms", values("cpu_ms"))
        if any(max(values("refused_percent")(side)) for side in sides):
            row(f"{kind}, without an answer or with an error, %", values("refused_percent"))

    for side, image in zip(sides, (left, right)):
        others = [s["first_scan"]["others"] for s in side["scan"]] + [r["others"] for s in side["load"] for r in s["requests"].values()]
        print(f"{image}: other processes used {statistics.mean(others):.1f} CPUs on average during the measures, {max(others):.1f} at most")
    print(f"\n{conditions}. Median of all rounds, with the lowest and the highest value.\n")
    print(f"| | {left.split('/')[-1]} | {right.split('/')[-1]} | ratio |\n|---|---:|---:|---:|")
    for label, one, other in rows:
        digits = digits_for(one + other)
        ratio = f"{statistics.median(other) / statistics.median(one):.2f}" if statistics.median(one) else ""
        print(f"| {label} | {spread(one, digits)} | {spread(other, digits)} | {ratio} |")
    Path(f"/out/{name}.json").write_text(json.dumps({"conditions": conditions, "left": left, "right": right, "rows": rows, "all": sides}, indent=1))


if __name__ == "__main__":
    main()
