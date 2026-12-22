#!/usr/bin/env bash
# Check that each accepted container-image vulnerability still rests on a true
# claim.
#
# `.trivyignore` is a plain list with no way to express why, and a suppressed
# finding is invisible by design — precisely the combination that lets an
# exception outlive its reasoning. The reasoning is asserted here instead.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
IGNORE_FILE="$ROOT_DIR/.trivyignore"

fail() {
  echo "container scan exception error: $1" >&2
  exit 1
}

[[ -f "$IGNORE_FILE" ]] || fail "$IGNORE_FILE is missing"

mapfile -t ignored < <(
  grep -oE '^(CVE|GHSA)-[A-Za-z0-9.-]+' "$IGNORE_FILE" | sort -u
)

for finding in "${ignored[@]}"; do
  case "$finding" in
    CVE-2026-14456 | CVE-2026-84782)
      # Accepted because nothing in the image loads OpenSSL: every TLS client is
      # rustls. A dependency switching to native-tls or openssl-sys would make
      # the library reachable and the exception wrong.
      if grep -qE '(native-tls|openssl-sys|openssl =)' "$ROOT_DIR/backend/Cargo.toml"; then
        fail "$finding assumes no OpenSSL TLS backend, but Cargo.toml now names one"
      fi
      if grep -qE '^(name = "openssl-sys"|name = "native-tls")' "$ROOT_DIR/backend/Cargo.lock"; then
        fail "$finding assumes OpenSSL is absent, but it is in the lockfile"
      fi
      for feature in "tls-rustls" "rustls-tls" "tokio1-rustls-tls"; do
        grep -Fq "$feature" "$ROOT_DIR/backend/Cargo.toml" \
          || fail "$finding assumes $feature is in use; it is gone"
      done
      ;;
    CVE-2026-136270)
      # Accepted because no exec in the backend container can raise privileges,
      # so the kernel never marks a program AT_SECURE: distroless with no
      # setuid files or shell, a nonroot user, and no-new-privileges.
      dockerfile="$ROOT_DIR/backend/Dockerfile.prod"
      grep -qE '^FROM gcr\.io/distroless/cc-debian12:nonroot@sha256:' "$dockerfile" \
        || fail "$finding assumes the backend runs on distroless cc-debian12:nonroot"
      grep -qE '^USER nonroot:nonroot$' "$dockerfile" \
        || fail "$finding assumes the backend image runs as nonroot"
      backend_service="$(awk '/^  backend:$/ {on = 1; next} on && /^  [a-z-]+:$/ {exit} on' "$ROOT_DIR/docker-compose.prod.yml")"
      for setting in 'no-new-privileges:true' '- ALL' 'read_only: true'; do
        grep -Fq -- "$setting" <<<"$backend_service" \
          || fail "$finding assumes the backend service keeps '$setting' in docker-compose.prod.yml"
      done
      ;;
    CVE-2026-146838)
      # Accepted because the process never leaves the "C" locale: the base has
      # no locales, none are added, and nothing calls into libc to change it.
      dockerfile="$ROOT_DIR/backend/Dockerfile.prod"
      grep -qE '^FROM gcr\.io/distroless/cc-debian12:nonroot@sha256:' "$dockerfile" \
        || fail "$finding assumes the backend runs on distroless cc-debian12:nonroot"
      if grep -qiE 'locale|LC_ALL|LANG=' "$dockerfile"; then
        fail "$finding assumes no locale is installed or selected, but Dockerfile.prod names one"
      fi
      if grep -rqE '(set|new|use)locale|wcs?n?r?tombs?\b' "$ROOT_DIR/backend/src"; then
        fail "$finding assumes nothing changes the C locale, but backend/src does"
      fi
      if grep -qE '^name = "(gettext-rs|gettext-sys)"' "$ROOT_DIR/backend/Cargo.lock"; then
        fail "$finding assumes nothing changes the C locale, but a dependency may"
      fi
      ;;
    *)
      fail "$finding has no justification check here; add one or remove the entry"
      ;;
  esac
done

echo "Container scan exceptions checked: ${#ignored[@]} finding(s) still justified"
