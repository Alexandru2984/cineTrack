#!/usr/bin/env python3
"""Fail closed on npm lockfile licenses, registries, and integrity metadata."""

from __future__ import annotations

import json
import sys
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent.parent
LOCKFILES = (ROOT / "frontend/package-lock.json", ROOT / "mobile/package-lock.json")
NPM_REGISTRY = "https://registry.npmjs.org/"

# This old Jest helper omits its license field from npm metadata, but ships an
# unmodified LICENSE-MIT file. Keep the exception exact so a version change has
# to be reviewed again instead of inheriting the decision silently.
LICENSE_EXCEPTIONS = {
    ("mobile/package-lock.json", "node_modules/exit", "0.1.2"): "MIT (LICENSE-MIT)",
}

# Packages allowed to run an npm install script. `npm ci` runs every
# preinstall/install/postinstall hook in the tree, so a new one is code that
# executes on CI runners and in the production image build before anything has
# looked at it. Two are reviewed: fsevents (a macOS-only native watcher, never
# installed on Linux) and unrs-resolver (a napi binary check). Anything else
# fails here and has to be added by name, which is the review.
INSTALL_SCRIPT_ALLOWLIST = {"fsevents", "unrs-resolver"}

# Keep this list exact and deliberately small. A dependency introducing a new
# license expression must be reviewed and explicitly approved. The one dual
# BSD/GPL package is accepted because consumers may choose its BSD terms; GPL
# by itself is never allow-listed.
ALLOWED_LICENSE_EXPRESSIONS = {
    "(BSD-3-Clause OR GPL-2.0)",
    "(MIT OR Apache-2.0)",
    "(MIT OR CC0-1.0)",
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 AND LGPL-3.0-or-later",
    "Apache-2.0 AND LGPL-3.0-or-later AND MIT",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BlueOak-1.0.0",
    "CC-BY-4.0",
    "CC0-1.0",
    "ISC",
    "LGPL-3.0-or-later",
    "MIT",
    "MIT AND Apache-2.0",
    "MIT AND ISC",
    "MIT-0",
    "MPL-2.0",
    "Python-2.0",
    "Unlicense",
}


def license_is_approved(expression: str) -> bool:
    """Return true only for an explicitly reviewed SPDX expression."""
    normalized = " ".join(expression.split())
    return normalized in ALLOWED_LICENSE_EXPRESSIONS


def target_is_in_tree(target: str) -> bool:
    """Whether a lockfile link target stays inside the workspace it belongs to.

    Relative, and not climbing out with `..` or an absolute path. Vendored code
    is reviewable in a diff; a link reaching outside the tree is not."""
    if target.startswith(("/", "~")) or ":" in target:
        return False
    parts = PurePosixPath(target).parts
    return bool(parts) and ".." not in parts


def validate_lockfile(path: Path) -> list[str]:
    relative = path.relative_to(ROOT).as_posix()
    data = json.loads(path.read_text(encoding="utf-8"))
    errors: list[str] = []

    if data.get("lockfileVersion") != 3:
        errors.append(f"{relative}: expected lockfileVersion 3")

    packages = data.get("packages")
    if not isinstance(packages, dict):
        return [f"{relative}: packages must be an object"]

    checked = 0
    for package_path, package in packages.items():
        if package_path == "":
            continue
        if not isinstance(package, dict):
            errors.append(f"{relative}:{package_path}: package metadata must be an object")
            continue

        # A `link: true` entry is a symlink npm creates for a dependency that
        # lives inside this repository, not something fetched from anywhere. It
        # carries no version, license or integrity because there is nothing to
        # carry them for — the real record is the target path, which is checked
        # like any other entry a few iterations later.
        #
        # The target still has to be inside the tree. A link pointing outside it
        # would be code that arrives from somewhere this policy cannot see,
        # which is the whole thing these checks exist to prevent.
        if package.get("link") is True:
            target = package.get("resolved")
            if not isinstance(target, str) or not target_is_in_tree(target):
                errors.append(
                    f"{relative}:{package_path}: link target {target!r} is outside the repository"
                )
            checked += 1
            continue

        version = str(package.get("version", ""))
        name = package_path.rsplit("node_modules/", 1)[-1]
        if package.get("hasInstallScript") and name not in INSTALL_SCRIPT_ALLOWLIST:
            errors.append(
                f"{relative}:{package_path}@{version}: unreviewed install script"
            )

        license_expression = package.get("license")
        exception = LICENSE_EXCEPTIONS.get((relative, package_path, version))
        if not isinstance(license_expression, str) or not license_expression.strip():
            if exception is None:
                errors.append(
                    f"{relative}:{package_path}@{version}: missing license metadata"
                )
        elif not license_is_approved(license_expression):
            errors.append(
                f"{relative}:{package_path}@{version}: unapproved license {license_expression!r}"
            )

        resolved = package.get("resolved")
        if resolved is not None:
            if not isinstance(resolved, str) or not resolved.startswith(NPM_REGISTRY):
                errors.append(
                    f"{relative}:{package_path}@{version}: unapproved package source {resolved!r}"
                )
            integrity = package.get("integrity")
            if not isinstance(integrity, str) or not integrity.startswith("sha512-"):
                errors.append(
                    f"{relative}:{package_path}@{version}: missing SHA-512 integrity"
                )
        checked += 1

    print(f"{relative}: checked {checked} dependency records")
    return errors


def main() -> int:
    errors = [error for path in LOCKFILES for error in validate_lockfile(path)]
    if errors:
        for error in errors:
            print(f"dependency policy error: {error}", file=sys.stderr)
        return 1
    print("npm dependency license, source, and integrity policy passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
