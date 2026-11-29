#!/usr/bin/env bash
# Check that each accepted RustSec advisory still rests on a true claim.
#
# An ignore entry is a statement about this deployment, not a judgement that the
# advisory is unimportant. Statements go stale: the code changes, and the
# exception keeps suppressing a finding that has quietly become real. cargo-audit
# has no way to notice that, so the reasoning is asserted here instead.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
AUDIT_CONFIG="$ROOT_DIR/backend/.cargo/audit.toml"

fail() {
  echo "rust audit exception error: $1" >&2
  exit 1
}

[[ -f "$AUDIT_CONFIG" ]] || fail "$AUDIT_CONFIG is missing"

# Every ignored advisory must be listed below with its own justification check.
# An unrecognised entry fails: adding an exception has to mean writing down why.
mapfile -t ignored < <(
  grep -oE '"RUSTSEC-[0-9]{4}-[0-9]{4}"' "$AUDIT_CONFIG" | tr -d '"' | sort -u
)

MANIFEST="$ROOT_DIR/backend/Cargo.toml"

# The built dependency tree, one crate per line. Empty when cargo cannot
# resolve it offline; the checks that need it say so instead of passing.
built_tree=""
if command -v cargo >/dev/null 2>&1; then
  if ! built_tree="$(cd "$ROOT_DIR/backend" && cargo tree --offline --prefix none 2>/dev/null)"; then
    built_tree=""
  fi
fi
tree_has() {
  printf '%s\n' "$built_tree" | grep -qE "^$1 v"
}

for advisory in ${ignored[@]+"${ignored[@]}"}; do
  case "$advisory" in
    RUSTSEC-2026-0459)
      # libsqlite3-sys is in Cargo.lock only because sqlx names its SQLite
      # driver through weak features; it must not be built.
      sqlx_line="$(grep -E '^sqlx = ' "$MANIFEST" || true)"
      [[ -n "$sqlx_line" ]] || fail "no sqlx dependency line in backend/Cargo.toml"
      case "$sqlx_line" in
        *'default-features = false'*) ;;
        *) fail "sqlx must keep default-features = false, or its sqlite driver may be built ($advisory)" ;;
      esac
      case "$sqlx_line" in
        *sqlite*) fail "sqlx enables an sqlite feature; libsqlite3-sys would be built ($advisory)" ;;
      esac
      if [[ -n "$built_tree" ]]; then
        tree_has cinetrack || fail "cargo tree output does not name the backend crate"
        tree_has sqlx-sqlite && fail "sqlx-sqlite is in the built tree ($advisory)"
        tree_has libsqlite3-sys && fail "libsqlite3-sys is in the built tree ($advisory)"
      else
        echo "note: cargo tree unavailable offline; $advisory checked against the manifest only" >&2
      fi
      ;;
    RUSTSEC-2026-0594)
      # cookie's nonce reuse is in PrivateJar, which only its `private`
      # feature compiles, and only bites a process that forks.
      actix_line="$(grep -E '^actix-web = ' "$MANIFEST" || true)"
      [[ -n "$actix_line" ]] || fail "no actix-web dependency line in backend/Cargo.toml"
      case "$actix_line" in
        *secure-cookies*) fail "actix-web enables secure-cookies, which compiles cookie's PrivateJar ($advisory)" ;;
      esac
      if grep -rqE '\bfork\s*\(|daemoniz|nix::unistd::fork' "$ROOT_DIR/backend/src"; then
        fail "the backend now forks; private cookie nonces could repeat ($advisory)"
      fi
      cookie_features=""
      if command -v cargo >/dev/null 2>&1; then
        if ! cookie_features="$(cd "$ROOT_DIR/backend" && cargo tree --offline -e features -i cookie 2>/dev/null)"; then
          cookie_features=""
        fi
      fi
      if [[ -n "$cookie_features" ]]; then
        if printf '%s\n' "$cookie_features" | grep -qE 'cookie feature "(private|secure)"'; then
          fail "cookie's private feature is enabled in the built tree ($advisory)"
        fi
      else
        echo "note: cargo tree unavailable offline; $advisory checked against the manifest only" >&2
      fi
      ;;
    *)
      fail "$advisory has no justification check here; add one or remove the ignore"
      ;;
  esac
done

# RUSTSEC-2026-0258 (h2) was retired from the ignore list by dropping the
# dependency: `actix-web` is taken without default features and without
# `http2`, so no h2 codec is compiled in. Turning the feature back on would
# reintroduce a vulnerable crate that no ignore entry covers any more, and
# `cargo audit` would start failing — but it would fail in CI, after the fact.
# Catch it at the declaration instead.
actix_web_line="$(grep -E '^actix-web = ' "$MANIFEST" || true)"
[[ -n "$actix_web_line" ]] || fail "no actix-web dependency line in backend/Cargo.toml"

case "$actix_web_line" in
  *'default-features = false'*) ;;
  *) fail "actix-web must be declared with default-features = false, or the http2 feature (and vulnerable h2 0.3) comes back" ;;
esac

case "$actix_web_line" in
  *'"http2"'*) fail "actix-web enables the http2 feature, which pulls in h2 0.3 (RUSTSEC-2026-0258); the server only ever serves HTTP/1.x" ;;
esac

# The feature list is what keeps h2 out, so prove it against the built tree
# rather than trusting the manifest text alone.
if printf '%s\n' "$built_tree" | grep -qE '^h2 v0\.3'; then
  fail "h2 0.3 is back in the dependency tree (RUSTSEC-2026-0258)"
fi

echo "Rust audit exceptions checked: ${#ignored[@]} advisory/advisories still justified; h2 stays out of the tree"
