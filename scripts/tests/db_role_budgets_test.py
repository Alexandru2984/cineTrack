#!/usr/bin/env python3
"""The application role must carry time budgets; the migration role must not.

There were none. `statement_timeout`, `lock_timeout` and
`idle_in_transaction_session_timeout` were 0 on the server and unset on every
role, so a statement that never finished held a pool connection until the
process died — twenty of those and the API answers nothing, because an HTTP
timeout does not cancel work already running in Postgres.

Asserted against the SQL the provisioning script emits rather than against a
live database, so it runs in CI: what matters is that the budgets are attached
to the role the application logs in as, and that a migration — which may
legitimately rewrite a table for minutes — is never cut off by them.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "provision_db_role.sh"
BUDGETS = ("statement_timeout", "lock_timeout", "idle_in_transaction_session_timeout")


def alter_statements(source: str) -> list[tuple[str, str]]:
    """Every `ALTER ROLE %I SET <budget>` and the role variable it targets."""
    pattern = re.compile(
        r"'ALTER ROLE %I SET (\w+) = ''[^']+''',\s*:'(\w+)'",
        re.MULTILINE,
    )
    return [(m.group(1), m.group(2)) for m in pattern.finditer(source)]


ROOT = SCRIPT.parent.parent
CONFIG = ROOT / "backend" / "src" / "config.rs"
MAIN = ROOT / "backend" / "src" / "main.rs"
# Batch jobs cron may have running at once inside the server's container.
CONCURRENT_BATCH_JOBS = 2


def connection_budget_errors(source: str) -> list[str]:
    """The application role must fit the server's pool and the batch jobs.

    The batch modes connect as the same role from inside the same container.
    With the role limit equal to the server's pool, a busy server left them
    nothing to connect with.
    """
    errors: list[str] = []
    app_limits = re.findall(
        r"'(?:CREATE|ALTER) ROLE %I[^']*CONNECTION LIMIT (\d+)',\s*:'app_role'", source
    )
    if not app_limits:
        return ["no CONNECTION LIMIT found for the application role"]
    server = re.search(r'bounded_env\("DATABASE_MAX_CONNECTIONS", (\d+)_u32', CONFIG.read_text())
    batch = re.search(r"const BATCH_POOL_CONNECTIONS: u32 = (\d+);", MAIN.read_text())
    if not server or not batch:
        return ["could not read the server pool default or the batch pool size"]
    # Each batch job: its pool plus the job lock's detached connection.
    needed = int(server.group(1)) + CONCURRENT_BATCH_JOBS * (int(batch.group(1)) + 1)
    for limit in {int(value) for value in app_limits}:
        if limit < needed:
            errors.append(
                f"application role CONNECTION LIMIT {limit} is below the {needed} the server "
                f"pool and {CONCURRENT_BATCH_JOBS} batch jobs can open"
            )
    return errors


def main() -> int:
    source = SCRIPT.read_text(encoding="utf-8")
    statements = alter_statements(source)
    errors: list[str] = []

    for budget in BUDGETS:
        targets = [role for setting, role in statements if setting == budget]
        if not targets:
            errors.append(f"{budget} is not applied to any role")
            continue
        if targets != ["app_role"]:
            errors.append(f"{budget} should apply to app_role alone, found {targets}")

    # The migration role must not inherit a budget by accident.
    for setting, role in statements:
        if role == "migration_role" and setting in BUDGETS:
            errors.append(
                f"{setting} is applied to the migration role; a long migration would be killed"
            )

    errors.extend(connection_budget_errors(source))

    if errors:
        for error in errors:
            print(f"db role budget error: {error}", file=sys.stderr)
        return 1

    print(f"db role budgets: {len(BUDGETS)} applied to the application role only")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
