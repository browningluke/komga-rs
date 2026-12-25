"""Collects results, prints a short summary, and writes all of them as JSON."""

import json
from collections import Counter, defaultdict
from pathlib import Path

from .compare import HIGH


class Report:
    def __init__(self, name):
        self.name = name
        self.count = Counter()
        self.failures = defaultdict(list)  # group: [(title, diffs, detail)]
        self.notes = []

    def add(self, group, title, diffs, detail=None):
        self.count[group] += 1
        if diffs:
            self.failures[group].append((title, diffs, detail or {}))

    def finish(self, examples=3):
        if not self.count:
            print("nothing was compared: no case matches the filter")
            return 2
        high = low = 0
        for group in sorted(self.failures, key=lambda g: g.split(" ")[::-1]):
            entries = self.failures[group]
            kinds = Counter((d.severity, d.kind if d.kind != "header" else f"header {d.where}") for _, diffs, _ in entries for d in diffs)
            bad = sum(any(d.severity == HIGH for d in diffs) for _, diffs, _ in entries)
            high += bad
            low += len(entries) - bad
            print(f"\n{'✗' if bad else '~'} {group}: {len(entries)} of {self.count[group]} differ ({', '.join(f'{k} {n}' + ('' if s == HIGH else ' (low)') for (s, k), n in kinds.most_common(6))})")
            shown = set()
            for title, diffs, _ in entries:
                signature = tuple(sorted({(d.kind, d.where) for d in diffs}))[:3]
                if signature in shown:
                    continue
                shown.add(signature)
                if len(shown) > examples:
                    print("    …")
                    break
                print(f"    {title}")
                for d in sorted(diffs, key=lambda d: d.severity)[:3]:
                    print(f"      {d.show()}")
                if len(diffs) > 3:
                    print(f"      and {len(diffs) - 3} more")
        file = Path("/out") / f"{self.name}.json"
        file.write_text(json.dumps({
            "compared": sum(self.count.values()), "high": high, "low": low, "notes": self.notes, "groups": self.count,
            "failures": {g: [{"case": t, "diffs": [vars(d) for d in diffs], **detail} for t, diffs, detail in e] for g, e in self.failures.items()},
        }, indent=1, ensure_ascii=False, default=repr))  # fmt: skip
        for note in self.notes:
            print(note)
        total = sum(self.count.values())
        print(f"\n{self.name}: {total} compared, {high} differ, {low} with only minor differences. Details: parity/out/{file.name}")
        return 1 if high else 0
