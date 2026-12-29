#!/usr/bin/env python3
"""The statement that applies a TMDB export, on a disposable PostgreSQL with the real schema.

Needs Docker. The container has no published port and keeps its data in memory.
"""

from __future__ import annotations

import datetime as dt
import importlib.util
import os
import subprocess
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path

for name in ("boto3", "botocore", "botocore.config"):
    sys.modules.setdefault(name, types.ModuleType(name))
sys.modules["botocore.config"].Config = object  # type: ignore[attr-defined]

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("sync_tmdb_catalog", ROOT / "scripts/sync_tmdb_catalog.py")
assert spec and spec.loader
sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sync)

# The image and digest of production, see docker-compose.prod.yml.
IMAGE = "postgres:16-alpine@sha256:57c72fd2a128e416c7fcc499958864df5301e940bca0a56f58fddf30ffc07777"
CONTAINER = f"cinetrack-catalog-test-{os.getpid()}"
ROWS = 5_000


def query(sql: str) -> str:
    command = sync.psql_command(CONTAINER, "postgres", "postgres", "-At", "-c", sql)
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()


def export(rows: dict[int, tuple[str, float]]) -> None:
    """Import one export: movie id to title and popularity."""
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "rows.tsv"
        source.write_text("".join(f"movie\t{i}\t{title}\tf\tf\t{popularity}\n" for i, (title, popularity) in rows.items()))
        sync.copy_tsv(CONTAINER, "postgres", "postgres", source)
    artifact = {"rows": len(rows), "sha256": "0" * 64, "key": "test"}
    sync.reconcile_catalog(CONTAINER, "postgres", "postgres", dt.date(2026, 1, 1), {"movie": artifact, "tv": artifact})


def stored() -> dict[int, tuple[str, float]]:
    lines = query("SELECT tmdb_id, title, popularity FROM catalog_external_ids JOIN catalog_external_titles USING (media_type, tmdb_id)")
    return {int(i): (title, float(popularity)) for i, title, popularity in (line.split("|") for line in lines.splitlines())}


class ReconcileTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        subprocess.run(
            ["docker", "run", "--detach", "--rm", "--name", CONTAINER, "--network", "none", "--env",
             "POSTGRES_HOST_AUTH_METHOD=trust", "--tmpfs", "/var/lib/postgresql/data", IMAGE],
            check=True, stdout=subprocess.DEVNULL,
        )
        cls.addClassCleanup(subprocess.run, ["docker", "stop", "--time", "2", CONTAINER], stdout=subprocess.DEVNULL)
        # The server restarts once after its first start, and only the final one listens on TCP.
        for _ in range(120):
            if subprocess.run(["docker", "exec", CONTAINER, "pg_isready", "-q", "-h", "127.0.0.1"]).returncode == 0:
                break
            time.sleep(0.5)
        migrations = sorted((ROOT / "backend/migrations").glob("*.sql"))
        sync.run_psql(CONTAINER, "postgres", "postgres", "\n".join(path.read_text() for path in migrations))

    def test_an_export_replaces_the_inventory(self) -> None:
        first = {1: ("Kept", 1.0), 2: ("Old title", 2.0), 3: ("Dropped", 3.0)}
        export(first)
        self.assertEqual(stored(), first)
        second = {1: ("Kept", 1.5), 2: ("New title", 2.0), 4: ("Added", 4.0)}
        export(second)
        self.assertEqual(stored(), second)

    def test_unchanged_titles_are_not_written(self) -> None:
        rows = {i: (f"Title {i}", 1.0) for i in range(1, ROWS + 1)}
        export(rows)
        before = query("SELECT md5(string_agg(ctid::text || xmin || xmax, ',' ORDER BY tmdb_id)) FROM catalog_external_titles WHERE tmdb_id <> 7")
        rows[7] = ("Changed", 1.0)
        export(rows)
        self.assertEqual(stored(), rows)
        # A row lock sets xmax, so this sees a row that was only locked too.
        after = query("SELECT md5(string_agg(ctid::text || xmin || xmax, ',' ORDER BY tmdb_id)) FROM catalog_external_titles WHERE tmdb_id <> 7")
        self.assertEqual(after, before)


if __name__ == "__main__":
    unittest.main()
