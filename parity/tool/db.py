"""Reads the databases of a server, SQLite files or PostgreSQL schemas, as the same Python values."""

import datetime
import os
import sqlite3
import time
from pathlib import Path

DB = os.environ.get("PARITY_DB", "sqlite")


class Database:
    def __init__(self, side):
        """side: left or right"""
        self.side = side
        if DB == "sqlite":
            self.main = self._open(Path(f"/{side}/database.sqlite"))
            self.tasks = self._open(Path(f"/{side}/tasks.sqlite"))
        else:
            import psycopg

            self.main = psycopg.connect(host=os.environ["PARITY_PG"], user="komga", password="komga", dbname=side, autocommit=True)

    def _open(self, file):
        # the shared memory file of the WAL is needed, so this can't be opened as read only
        connection = sqlite3.connect(file, timeout=30, isolation_level=None, check_same_thread=False)
        connection.execute("pragma query_only = on")
        return connection

    def tables(self):
        if DB == "sqlite":
            names = [r[0] for r in self.main.execute("select name from sqlite_master where type = 'table' and name not like 'sqlite_%'")]
        else:
            names = [r[0] for r in self.main.execute("select tablename from pg_tables where schemaname = 'komga'")]
        return sorted(n.lower() for n in names if "flyway" not in n.lower() and not n.lower().startswith("temp_"))

    def rows(self, table):
        name = f'"{table}"' if DB == "sqlite" else f'komga."{table}"'
        cursor = self.main.execute(f"select * from {name}")
        columns = [d[0].lower() for d in cursor.description]
        return [dict(zip(columns, map(plain, row))) for row in cursor]

    def pending_tasks(self):
        if DB == "sqlite":
            return self.tasks.execute("select count(*) from task").fetchone()[0]
        return self.main.execute("select count(*) from komga_tasks.task").fetchone()[0]

    def wait_idle(self, seconds=600, settle=1.0):
        """Waits until no task was seen for some time: tasks can add other tasks."""
        end, quiet = time.time() + seconds, None
        while time.time() < end:
            try:
                pending = self.pending_tasks()
            except Exception as e:  # not created yet, or locked
                if "no such table" not in str(e) and "locked" not in str(e) and "exist" not in str(e):
                    raise
                pending = 1
            if pending:
                quiet = None
            elif quiet is None:
                quiet = time.time()
            elif time.time() - quiet >= settle:
                return
            time.sleep(0.1)
        raise SystemExit(f"tasks of the {self.side} server did not finish in {seconds} s, {self.pending_tasks()} left")


def plain(value):
    if isinstance(value, datetime.datetime):
        return value.isoformat(sep=" ")
    if isinstance(value, datetime.date):
        return value.isoformat()
    return bytes(value) if isinstance(value, memoryview) else value
