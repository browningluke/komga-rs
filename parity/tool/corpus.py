"""Loads the requests of parity/corpus and the sequences of parity/sequences.

Names between braces are replaced with ids of the data: {book.harbor1}, see corpus/names.toml.
{book.*} makes one request for each name listed there. <<a|b>> makes one request for each choice.
"""

import itertools
import json
import re
import tomllib
from pathlib import Path
from urllib.parse import quote, unquote

ROOT = Path("/parity")
NAME = re.compile(r"\{(\w+)\.([\w*-]+)\}")
CHOICE = re.compile(r"<<(.*?)>>", re.S)
NAMED = tomllib.loads((ROOT / "corpus/names.toml").read_text())


class Names:
    """Finds the ids of the named entities in a database, once they are needed."""

    def __init__(self, rows, variables=None, client=None):
        self.client = client
        self.rows, self.cache, self.tables = rows, {}, {}
        self.variables = variables if variables is not None else {}

    def table(self, name):
        if name not in self.tables:
            self.tables[name] = self.rows(name)
        return self.tables[name]

    def forget(self):
        self.cache.clear()
        self.tables.clear()

    def get(self, kind, name):
        if kind == "var":
            return self.variables[name]
        key = (kind, name)
        if key not in self.cache:
            self.cache[key] = self.find(kind, name)
        return self.cache[key]

    def by_url(self, table, path):
        for row in self.table(table):
            if unquote(row["url"]).removeprefix("file:").rstrip("/") == f"/books/{path}":
                return row["id"]
        raise KeyError(f"no {table} for {path}")

    def find(self, kind, name):
        value = NAMED.get(kind, {}).get(name)
        if kind in NAMED and value is None:
            raise KeyError(f"{kind}.{name} is not in names.toml")
        if kind in ("book", "series"):
            return self.by_url(kind, value)
        if kind == "lib":
            return next(r["id"] for r in self.table("library") if r["root"].rstrip("/").endswith(f"/books/{name}"))
        if kind in ("collection", "readlist"):
            return next(r["id"] for r in self.table(kind) if r["name"] == value)
        if kind == "user":
            return next(r["id"] for r in self.table("user") if r["email"].startswith(f"{name}@"))
        if kind == "apikey":
            return next(r["id"] for r in self.table("user_api_key") if r["comment"] == f"{name} key")
        if kind == "hash":  # of files and pages
            table, path, column, index = value
            row = self.by_url("book", path)
            if table == "book":
                return next(r[column] for r in self.table("book") if r["id"] == row)
            return next(r[column] for r in self.table("media_page") if r["book_id"] == row and r["number"] == index)
        if kind == "key":
            return self.client.keys[name]
        if kind == "asset":
            folder, start, extension = value
            return next(p for p in self.client.assets() if p.startswith(f"{folder}/{start}") and p.endswith(f".{extension}"))
        if kind == "poster":  # of an entity, by type, in the order of creation
            table, owner, type, index = value
            entity, _, key = owner.partition(".")
            column = {"book": "book_id", "series": "series_id", "collection": "collection_id", "readlist": "readlist_id"}[entity]
            rows = [r for r in self.table(table) if r[column] == self.get(entity, key) and r["type"] == type]
            return sorted(rows, key=lambda r: (r["created_date"], r["id"]))[index]["id"]
        raise KeyError(f"unknown name: {kind}.{name}")


def fill(text, names):
    return NAME.sub(lambda m: names.get(m[1], m[2]), text)


def expand(text):
    """All texts for the choices and the {kind.*} of a text."""
    texts = [""]
    parts = re.split(r"(<<.*?>>|\{\w+\.\*\})", text, flags=re.S)
    for part in parts:
        if match := CHOICE.fullmatch(part):
            options = [x for option in match[1].split("|") for x in expand(option)]
        elif part.endswith(".*}"):
            kind = part[1:-3]
            options = [f"{{{kind}.{name}}}" for name in NAMED[kind]]
        else:
            options = [part]
        texts = [a + b for a, b in itertools.product(texts, options)]
    return texts


def as_list(value):
    return value if isinstance(value, list) else [value]


class Operations:
    """The operations of openapi.json, to find which one a request belongs to."""

    def __init__(self):
        spec = json.loads(Path("/openapi.json").read_text())
        self.all = {}
        for path, methods in spec["paths"].items():
            for method, operation in methods.items():
                if method in ("get", "post", "put", "patch", "delete"):
                    self.all[f"{method.upper()} {path}"] = operation["operationId"]
        self.patterns = [(op.split(" ")[0], re.compile(self.pattern(op.split(" ")[1])), op) for op in sorted(self.all, key=lambda op: (op.count("{"), "*" in op, op))]

    def pattern(self, path):
        text = "".join(".+" if part == "{resource}" else "[^/]+" if part[0] == "{" or part == "*" else re.escape(part) for part in re.split(r"(\{\w+\}|\*)", path) if part)
        return text + "$"

    def find(self, method, path):
        path = path.split("?")[0]
        for m, pattern, op in self.patterns:
            if m == method and pattern.match(path):
                return op
        # not in the specification: group by the path with names instead of ids
        return f"{method} {re.sub(r'/[0-9A-HJKMNP-TV-Z]{13}(?=/|$)', '/{id}', path)}"


def load(folder, key, filters=()):
    """[(file name, entry)] of all files of a folder"""
    out = []
    for file in sorted((ROOT / folder).glob("*.toml")):
        if file.name == "names.toml":
            continue
        data = tomllib.loads(file.read_text())
        for entry in data.get(key, []):
            out.append((file.stem, {**data.get("defaults", {}), **entry}))
    return out


def template(method, path, operations):
    """The operation for a path which still has names in it."""
    return operations.find(method, NAME.sub("0000000000000", path))


def requests(filters=()):
    """Every request of the corpus, before names are replaced."""
    operations = Operations()
    out = []
    for file, case in load("corpus", "case"):
        for action in expand(case["request"]):
            method, _, full = action.partition(" ")
            for query in itertools.chain.from_iterable(expand(q) for q in as_list(case.get("query", ""))):
                for body in itertools.chain.from_iterable(expand(b) for b in as_list(case.get("body", ""))):
                    for headers in as_list(case.get("headers", {})):
                        for user in case["users"]:
                            url = full + (("&" if "?" in full else "?") + query if query else "")
                            request = {"file": file, "op": template(method, full, operations), "method": method, "path": url, "user": user, "headers": headers, "body": body or None,
                                       **{k: case[k] for k in ("serial", "stream", "type", "unordered", "unordered_postgres", "ignore", "etag") if k in case}}  # fmt: skip
                            text = f"{file} {request['op']} {operations.all.get(request['op'], '')} {user} {method} {url} {body}"
                            if not filters or any(f in text for f in filters):
                                out.append(request)
    return out


def escape(path):
    """Encodes what an HTTP client has to, and leaves the rest as written in the corpus."""
    return quote(path, safe="%/?&=+,:;@!$'()*[]{}|~#\"<>\\^`")


def main():
    operations = Operations()
    covered = {}
    for request in requests():
        covered.setdefault(request["op"], set()).add("read")
    for _, step in load("sequences", "step"):
        for action in expand(step["do"]) if "do" in step else []:
            method, _, full = action.partition(" ")
            covered.setdefault(template(method, full, operations), set()).add("write")
    missing = [op for op in operations.all if op not in covered]
    print(f"{len(operations.all) - len(missing)} of {len(operations.all)} operations have a case")
    for op in missing:
        print("  missing:", op, operations.all[op])
    others = sorted(op for op in covered if op not in operations.all)
    print(f"{len(others)} other endpoints and error cases")
    print(f"{len(requests())} requests to compare, {len(load('sequences', 'step'))} steps in sequences")


if __name__ == "__main__":
    main()
