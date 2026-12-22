#!/usr/bin/env python3
"""Fail on npm audit findings that have not been reviewed and accepted here.

`npm audit` cannot express "known, assessed, and accepted", so a single
unfixable advisory in a transitive build dependency blocks every pull request
in the repository. This wraps the audit instead: anything not listed below is
still a failure, and the listing is deliberately brittle so an accepted risk
cannot quietly outlive the reasoning behind it.

An exception is keyed by package and advisory, and pinned to the exact version
that was reviewed. Bumping the dependency invalidates the entry and forces the
assessment to happen again rather than inheriting the old decision. A listed
advisory that no longer appears is also an error, so entries get deleted when
upstream fixes them instead of accumulating forever.
"""

from __future__ import annotations

import importlib.util
from pathlib import Path

MOBILE = Path(__file__).resolve().parent.parent
LOCKFILE = MOBILE / "package-lock.json"
# Moderate, not high: the November 2026 review found nine moderate advisories
# that nothing here would ever have reported, all of them one minimatch issue.
# Accepting it below, by name and version, is the point: an accepted risk is
# written down and re-examined when the dependency moves, rather than invisible.
AUDIT_LEVEL = "moderate"

# Running `npm audit` safely — bounding the call, retrying an outage, and
# telling "no advisories" apart from "no answer" — is the same problem in both
# clients and lives in one place. See `scripts/npm_audit.py` for why each of
# those three is necessary; all three were learned the same morning.
_RUNNER = Path(__file__).resolve().parents[2] / "scripts/npm_audit.py"
_SPEC = importlib.util.spec_from_file_location("npm_audit", _RUNNER)
assert _SPEC is not None and _SPEC.loader is not None
npm_audit = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(npm_audit)

AuditUnavailable = npm_audit.AuditUnavailable

# (package, advisory) -> (reviewed version, why it is accepted)
#
# The two image-size advisories that used to open this list are gone, not
# accepted: metro dropped image-size in 0.84.5, and the last copy came from the
# older metro the lockfile still carried for react-native's CLI plugin. So is
# node-forge's GHSA-86w9-cpqp-85rv, accepted from 2026-10-02 until 1.4.1 fixed
# it, and zod's GHSA-mrhx-c7xc-m3w5, accepted from 2026-10-25 for Expo CLI's
# own zod 3 until the advisory sweep of 2026-11-08 moved it to a patched one.
# minimatch's GHSA-g3hv-75wg-m249 was accepted from 2026-11-16 for the 10.x
# copies under @expo/fingerprint and @typescript-eslint/typescript-estree, and
# left on 2026-11-18 when package.json overrode both to 11.0.5: they call only
# minimatch(), new Minimatch(), match, negate and pattern, which 11 keeps, and
# the Expo fingerprint hashes came out identical. Both overrides, and the copy
# glob brings, moved to 11.0.10 on 2026-12-04 for GHSA-cf2h-pxjq-68xw and
# GHSA-hqmv-qgp3-jx75. picomatch's
# GHSA-fc5q-39xc-vjpf was accepted on 2026-11-18 because no release fixed it,
# and removed on 2026-11-22 because GitHub had withdrawn the advisory itself.
# glob's GHSA-c6wh-w8c3-cv3g was accepted from 2026-12-04 for Jest 29's glob 7,
# which never had the flaw, until the advisory itself was narrowed to the
# versions that do on 2026-12-21.
ACCEPTED: dict[tuple[str, str], tuple[str, str]] = {
    # plist GHSA-rwwr-mcmf-whxp (high, 2026-12-21): a small binary property list
    # whose objects refer to each other exhausts memory in `parseBinary`. That
    # parser arrived in a later major. plist 3.1.1, the copy here, is
    # `lib/build.js` and `lib/parse.js`: XML only, with no `parseBinary` to call.
    # The range says `< 5.0.1` all the same.
    #
    # It is reached through @expo/config-plugins > xcode > simple-plist, which
    # generates the iOS project from this repository's own files on a build
    # machine. simple-plist requires it as CommonJS with a default export, and
    # 5.x is ES modules without one, so an override would break that path.
    # Nothing of it ships in the app.
    #
    # Invalidated by: any change to the plist version. Remove it once
    # simple-plist or xcode moves to a fixed one.
    ("plist", "GHSA-rwwr-mcmf-whxp"): (
        "3.1.1",
        "plist 3.1.1 parses XML only and has none of the binary parser the advisory is about",
    ),
    # css-what GHSA-2xp8-p559-r942, GHSA-4x64-245j-54h4 and GHSA-9j36-46c5-8qff
    # (moderate, 2026-12-10): deeply nested selectors overflow the stack when
    # parsed or serialized, and structural delimiters in a selector are
    # re-emitted as given. All three need a selector from an untrusted source.
    #
    # css-what 6.2.2 is here only through css-select 5, which react-native-svg
    # uses for the `<style>` support in its separate `react-native-svg/css`
    # entry (SvgCss, SvgCssUri, LocalSvg). The main `react-native-svg` entry
    # never imports it. The app draws its few SVGs as components from the main
    # entry, and Metro bundles only what is imported, so no selector is ever
    # parsed. The fix is css-what 8.1, a new major that css-select 5 does not
    # accept, and react-native-svg 15.16.2 (the latest) still requires
    # css-select 5. `scripts/tests/audit_exceptions_gate_test.py` fails if app
    # code imports the css entry, css-select or css-what.
    #
    # Invalidated by: any change to the css-what version, or an import of the
    # css entry. Remove these once react-native-svg moves to a fixed css-select.
    ("css-what", "GHSA-2xp8-p559-r942"): (
        "6.2.2",
        "css-what is reached only through react-native-svg/css, which the app never imports, so no selector is parsed",
    ),
    ("css-what", "GHSA-4x64-245j-54h4"): (
        "6.2.2",
        "css-what is reached only through react-native-svg/css, which the app never imports, so no selector is emitted",
    ),
    ("css-what", "GHSA-9j36-46c5-8qff"): (
        "6.2.2",
        "css-what is reached only through react-native-svg/css, which the app never imports, so no selector is serialized",
    ),
    # domutils GHSA-42h4-gpjh-8xhf (high), GHSA-qx47-vpjg-465w,
    # GHSA-f3vc-4w2g-4762, GHSA-5pwf-qwq7-cwxj and GHSA-pvqx-4ghw-x6gp
    # (moderate, 2026-12-22): a deeply nested or very wide document costs
    # quadratic time or overflows the stack. All five need a document from an
    # untrusted source.
    #
    # domutils 3.2.2 has the same single way in as css-what above: css-select 5,
    # required only by `react-native-svg/css`. A production Android bundle
    # exported on 2026-12-22 held none of its functions. The fix is domutils
    # 4.1, which is ES modules only and outside the range of css-select 5, and
    # react-native-svg 15.16.2 (the latest) still requires css-select 5. The
    # same test guards it.
    #
    # Invalidated by: any change to the domutils version, or an import of the
    # css entry. Remove these once react-native-svg moves to a fixed css-select.
    ("domutils", "GHSA-42h4-gpjh-8xhf"): (
        "3.2.2",
        "domutils is reached only through react-native-svg/css, which the app never imports, so no document is reduced to its subsets",
    ),
    ("domutils", "GHSA-qx47-vpjg-465w"): (
        "3.2.2",
        "domutils is reached only through react-native-svg/css, which the app never imports, so no document is searched",
    ),
    ("domutils", "GHSA-f3vc-4w2g-4762"): (
        "3.2.2",
        "domutils is reached only through react-native-svg/css, which the app never imports, so no text is extracted",
    ),
    ("domutils", "GHSA-5pwf-qwq7-cwxj"): (
        "3.2.2",
        "domutils is reached only through react-native-svg/css, which the app never imports, so no document is searched",
    ),
    ("domutils", "GHSA-pvqx-4ghw-x6gp"): (
        "3.2.2",
        "domutils is reached only through react-native-svg/css, which the app never imports, so no nodes are compared",
    ),
}


def installed_version(package: str) -> str | None:
    """Resolve what the lockfile actually pins, so an upgrade breaks the entry."""
    return npm_audit.lockfile_versions(LOCKFILE, package)


def audit_findings() -> dict[tuple[str, str], str]:
    """Map (package, advisory) -> title for every finding at AUDIT_LEVEL or above."""
    report = npm_audit.audit(MOBILE, AUDIT_LEVEL)
    return npm_audit.findings(report, AUDIT_LEVEL)


def main() -> int:
    try:
        findings = audit_findings()
    except AuditUnavailable as error:
        npm_audit.warn_unavailable(error)
        return 0
    return npm_audit.enforce_exceptions(findings, ACCEPTED, installed_version, AUDIT_LEVEL)


if __name__ == "__main__":
    raise SystemExit(main())
