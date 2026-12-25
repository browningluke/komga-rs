"""Compares the contents of two databases. Rows are matched by what identifies them, never by generated ids."""

import re
from collections import defaultdict

from .compare import Diff, TSID, brief

# What identifies a row, in the order in which tables can be matched: later ones refer to ids of earlier ones.
KEYS = {
    "library": ["name"],
    "user": ["email"],
    "series": ["url", "deleted_date?"],
    "book": ["url", "deleted_date?"],
    "collection": ["name"],
    "readlist": ["name"],
    "user_api_key": ["user_id", "comment"],
    "thumbnail_book": ["book_id", "type", "url", "width", "height", "selected"],
    "thumbnail_series": ["series_id", "type", "url", "width", "height", "selected"],
    "thumbnail_collection": ["collection_id", "type", "width", "height", "selected"],
    "thumbnail_readlist": ["readlist_id", "type", "width", "height", "selected"],
    "sync_point": ["user_id", "api_key_id"],
    "historical_event": ["type", "book_id", "series_id"],
    "historical_event_properties": ["id", "key"],
    "media": ["book_id"],
    "media_page": ["book_id", "number"],
    "media_file": ["book_id", "file_name"],
    "book_metadata": ["book_id"],
    "book_metadata_aggregation": ["series_id"],
    "series_metadata": ["series_id"],
    "sidecar": ["url"],
    "read_progress": ["book_id", "user_id"],
    "read_progress_series": ["series_id", "user_id"],
    "collection_series": ["collection_id", "series_id"],
    "readlist_book": ["readlist_id", "book_id"],
    "page_hash": ["hash"],
    "page_hash_thumbnail": ["hash"],
    "server_settings": ["key"],
    "client_settings_global": ["key"],
    "client_settings_user": ["user_id", "key"],
    "sync_point_book": ["sync_point_id", "book_id"],
    "sync_point_readlist": ["sync_point_id", "readlist_id"],
    "authentication_activity": ["email", "source", "success", "error", "user_agent", "api_key_comment"],
}  # other tables: all columns

# Values which are random or belong to the server, with the reason. They are compared by shape only.
SHAPES = {
    ("user", "password"): "bcrypt has a random salt",
    ("user_api_key", "api_key"): "hash of a random key",
    ("server_settings", "value", "REMEMBER_ME_KEY"): "random",
}
# Files written during the run, by a conversion or by removing pages, have the moment in their zip entries.
NEW_FILE_HASHES = {"file_hash", "file_hash_koreader"}
IGNORED_TABLES = {
    "spring_session": "sessions are not shared between servers",
    "spring_session_attributes": "sessions are not shared between servers",
}


def compare_tables(left, right, comparator, report, group="table", only=None, seen=None):
    """`seen`: differences found by earlier calls, which are not reported again"""
    ids = comparator.ids
    tables = only or sorted(set(left.tables()) | set(right.tables()))
    for table in [t for t in KEYS if t in tables] + [t for t in tables if t not in KEYS]:
        if table in IGNORED_TABLES:
            continue
        rows = []
        for side in (left, right):
            try:
                rows.append(side.rows(table))
            except Exception as e:
                report.add(f"{group} {table}", "table", [Diff("table", table, "", str(e))])
        if len(rows) < 2:
            continue
        a, b = rows
        if a and b and list(a[0]) != list(b[0]):
            report.add(f"{group} {table}", "columns", [Diff("columns", table, list(a[0]), list(b[0]))])
            continue
        compare_rows(table, a, b, comparator, report, f"{group} {table}", ids, seen if seen is not None else set())


def compare_rows(table, a, b, comparator, report, group, ids, seen):
    def add(title, diffs):
        new = [d for d in diffs if (table, title, repr(d)) not in seen]
        seen.update((table, title, repr(d)) for d in new)
        report.add(group, title, new)

    columns = KEYS.get(table) or (list((a or b)[0]) if a or b else [])
    groups = [defaultdict(list), defaultdict(list)]
    for side, rows in enumerate((a, b)):
        for row in rows:
            groups[side][identity(row, columns, comparator, ids if side == 0 else None)].append(row)
    for key in sorted(set(groups[0]) | set(groups[1])):
        x, y = [sorted(g.get(key, []), key=lambda r: order(r)) for g in groups]
        for i in range(max(len(x), len(y))):
            title = " ".join(k for k in key if k)[:200] or "(empty)"
            if i >= len(y):
                add(title, [Diff("missing row", table, show(x[i]), None)])
            elif i >= len(x):
                add(title, [Diff("extra row", table, None, show(y[i]))])
            else:
                add(title, compare_row(table, x[i], y[i], comparator))


def identity(row, columns, comparator, to_right):
    out = []
    for column in columns:
        optional = column.endswith("?")
        value = row.get(column.rstrip("?"))
        if optional:
            out.append("" if value is None else "set")
        elif isinstance(value, str):
            out.append(comparator.reduce(value, to_right.to_right if to_right else None))
        else:
            out.append("" if value is None else brief(value) if not isinstance(value, bytes) else value.hex()[:64])
    return tuple(out)


def order(row):
    return (str(row.get("created_date") or row.get("timestamp") or row.get("date_time") or ""), str(row.get("id") or ""), repr(row))


def compare_row(table, a, b, comparator):
    out = []
    new_file = table == "book" and all(comparator.recent(row["file_last_modified"]) for row in (a, b))
    for column in a:
        x, y = a[column], b[column]
        shape = (table, column) in SHAPES or (table, column, a.get("key")) in SHAPES or (new_file and column in NEW_FILE_HASHES)
        if shape and isinstance(x, str) and isinstance(y, str):
            x, y = [v[:7] + re.sub(r"[./\w]", "x", v[7:]) if v.startswith("$2") else re.sub(r"\w", "x", v) for v in (x, y)]
        out += comparator.values(x, y, column)
    return out


def show(row):
    return brief({k: (v.hex()[:20] + "…" if isinstance(v, bytes) else v) for k, v in row.items() if v not in (None, "", 0, False)})


def snapshot_ids(db):
    """All ids of the starting data: these must stay the same."""
    found = set()
    for table in db.tables():
        for row in db.rows(table):
            found.update(v for k, v in row.items() if (k == "id" or k.endswith("_id")) and isinstance(v, str) and TSID.fullmatch(v))
    return found
