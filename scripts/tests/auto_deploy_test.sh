#!/usr/bin/env bash
# Contract tests for scripts/auto_deploy.sh.
#
# This script deploys production without a person watching, so the decisions it
# makes on its own are the ones that need proving here: what it refuses to ship,
# and whether it can put back what it replaced.
#
# The rollback branch matters most. It runs only when a deploy has already
# failed, which is exactly when nobody wants to discover it was never exercised.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK_DIR="$(mktemp -d)"
cleanup() {
  # Released job copies are read-only on purpose.
  chmod -R u+w "$WORK_DIR"
  rm -rf -- "$WORK_DIR"
}
trap cleanup EXIT

FAILURES=0
fail() { printf 'FAIL  %s\n' "$1"; FAILURES=$((FAILURES + 1)); }
pass() { printf 'ok    %s\n' "$1"; }

# ── A fixture repository, so expectations are facts ─────────────────────
REPO="$WORK_DIR/repo"
mkdir -p "$REPO"/{backend/migrations,scripts,nginx,mobile}
git -C "$REPO" init --quiet
git -C "$REPO" config user.email deploy@test.invalid
git -C "$REPO" config user.name "Deploy Test"

printf 'services: {}\n' > "$REPO/docker-compose.prod.yml"
mkdir -p "$REPO/ops/prometheus"
printf 'global: {}\n' > "$REPO/ops/prometheus/prometheus.yml"
printf 'groups: [] # base rules\n' > "$REPO/ops/prometheus/cinetrack-alerts.yml"
printf 'vhost\n' > "$REPO/nginx/vazute.com.conf"
cat > "$REPO/scripts/provision_db_role.sh" <<'PROV'
#!/usr/bin/env bash
exit 0
PROV
chmod +x "$REPO/scripts/provision_db_role.sh"
# The jobs cron runs. Each one prints the revision marker of its own release,
# so a test can tell which release a run really used.
cp "$ROOT_DIR/scripts/run_job.sh" "$REPO/scripts/run_job.sh"
SHELL_JOBS=(auto_deploy backup_restore_drill backup_to_r2 check_deploy_drift
  hydrate_tmdb_catalog monitoring_watchdog sync_release_schedules)
for job in "${SHELL_JOBS[@]}"; do
  cat > "$REPO/scripts/$job.sh" <<'JOB'
#!/usr/bin/env bash
cat "$(dirname "${BASH_SOURCE[0]}")/marker"
JOB
done
printf '#!/usr/bin/env python3\nimport json\n' > "$REPO/scripts/indexnow_submit.py"
# Stands for the import: it reads its release, waits to be told to go on, and
# reads the release again.
cat > "$REPO/scripts/sync_tmdb_catalog.py" <<'JOB'
#!/usr/bin/env python3
import os, pathlib, time
marker = pathlib.Path(__file__).with_name("marker")
print(marker.read_text().strip(), os.environ["ENV_FILE"], flush=True)
gate = os.environ.get("IMPORT_GATE")
while gate and not os.path.exists(gate):
    time.sleep(0.05)
print(marker.read_text().strip(), flush=True)
JOB
chmod +x "$REPO"/scripts/*
printf 'base\n' > "$REPO/scripts/marker"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "base"
BASE="$(git -C "$REPO" rev-parse HEAD)"

printf 'fn main() {}\n' > "$REPO/backend/main.rs"
printf 'code-only\n' > "$REPO/scripts/marker"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "code only, no schema"
CODE_ONLY="$(git -C "$REPO" rev-parse HEAD)"

printf 'ALTER TABLE t ADD COLUMN c int;\n' > "$REPO/backend/migrations/20260101_x.sql"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "adds a migration"
WITH_MIGRATION="$(git -C "$REPO" rev-parse HEAD)"

printf 'export default {}\n' > "$REPO/mobile/App.tsx"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "touches the mobile app"
TOUCHES_MOBILE="$(git -C "$REPO" rev-parse HEAD)"

printf 'groups: [] # changed rules\n' > "$REPO/ops/prometheus/cinetrack-alerts.yml"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "changes the alert rules"
RULES_CHANGED="$(git -C "$REPO" rev-parse HEAD)"

printf '#!/usr/bin/env python3\nimport no_such_module_here\n' > "$REPO/scripts/indexnow_submit.py"
git -C "$REPO" add -A
git -C "$REPO" commit --quiet -m "a job needs a module this host does not have"
JOB_BROKEN="$(git -C "$REPO" rev-parse HEAD)"

STUB_DIR="$WORK_DIR/bin"
mkdir -p "$STUB_DIR"

# `docker` records what it was asked to do, so the test can assert on the
# actions taken rather than only on the final state.
cat > "$STUB_DIR/docker" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$STUB_ACTIONS"
case "$1" in
  inspect)
    # The monitoring sync asks which directories Prometheus mounts.
    if [[ "$*" == *Mounts* ]]; then printf '%s\n' "${STUB_PROM_MOUNT:-}"; exit 0; fi
    if [[ "$*" == *State.Running* ]]; then printf '%s\n' "${STUB_PROM_RUNNING:-true}"; exit 0; fi
    if [[ "$*" == *Config.Image* ]]; then printf '%s\n' "${STUB_PROM_IMAGE-prom/prometheus:running}"; exit 0; fi
    if [[ "$*" == *'{{.Image}}'* ]]; then printf 'sha256:running-%s\n' "${*: -1}"; exit 0; fi
    # After the swap the containers report the new revision, and after a
    # rollback the old one again.
    if [[ "${STUB_SWAPS:-1}" == 1 ]] && grep -q ' up -d$' "$STUB_ACTIONS" \
        && ! grep -q 'tag cinetrack-backend:rollback cinetrack-backend:latest' "$STUB_ACTIONS"; then
      printf '%s' "$STUB_TARGET"; exit 0
    fi
    printf '%s' "${STUB_DEPLOYED_REVISION:-}"; exit 0 ;;
  compose)
    # Which step of the release fails, by a word of its command line.
    if [[ -n "${STUB_COMPOSE_FAILS:-}" && "$*" == *"$STUB_COMPOSE_FAILS" ]] \
        && ! grep -q 'tag cinetrack-backend:rollback cinetrack-backend:latest' "$STUB_ACTIONS"; then
      exit 1
    fi ;;
  image)   exit 0 ;;   # `image inspect`: the saved images exist
  run)     [[ "$*" == *promtool* ]] && exit "${STUB_PROMTOOL_EXIT:-0}" ;;
  # The real page is hundreds of kilobytes, and the reload line comes early.
  # A reader that stops at that line leaves the writer with nowhere to write.
  exec)    printf 'prometheus_config_last_reload_successful %s\n' "${STUB_PROM_RELOAD:-1}"
           # The stub writes it itself, so a closed pipe kills it with SIGPIPE
           # exactly as it kills wget.
           printf 'go_gc_duration_seconds{quantile="0"} 0 %.0s\n' {1..50000}; exit 0 ;;
  logs)    [[ "${STUB_LOGS_FAIL:-0}" == 1 ]] && exit 1
           printf 'backend log before the swap\n'; exit 0 ;;
esac
exit 0
STUB
chmod +x "$STUB_DIR/docker"

# `curl` is the health check. Whether production comes back is the variable.
#
# `recover` is the realistic failure: the new revision is bad and putting the
# old image back fixes it. It is modelled by answering healthy only once the
# rollback has actually been performed, so the test cannot pass by reporting a
# rollback it never did.
# `curl` is now the only thing the script talks to the outside with: the GitHub
# API and both health probes. A file named "FAIL" makes the call fail the way a
# rate limit or a network error would.
cat > "$STUB_DIR/curl" <<'STUB'
#!/usr/bin/env bash
url="${*: -1}"
case "$url" in
  *check-runs*)
    [[ "$(cat "$STUB_CHECKS_FILE")" == FAIL ]] && exit 22
    cat "$STUB_CHECKS_FILE"; exit 0 ;;
  *actions/runs*)
    [[ -z "${STUB_RUNS_FILE:-}" ]] && { printf '{"total_count":0,"workflow_runs":[]}'; exit 0; }
    [[ "$(cat "$STUB_RUNS_FILE")" == FAIL ]] && exit 22
    cat "$STUB_RUNS_FILE"; exit 0 ;;
  *api.github.com*/status*)
    [[ "$(cat "$STUB_STATUS_FILE")" == FAIL ]] && exit 22
    cat "$STUB_STATUS_FILE"; exit 0 ;;
  http://127.0.0.1:*) mode="${STUB_HEALTHY:-1}" ;;
  *)                  mode="${STUB_EDGE_HEALTHY:-1}" ;;
esac
# The page names one script, the way the built index.html does.
answer() {
  case "$url" in
    *:8091/) printf '<script type="module" src="/assets/index-abc.js"></script>\n' ;;
    *:8091/assets/*) [[ "${STUB_ASSET_MISSING:-0}" == 1 ]] \
        && ! grep -q "tag cinetrack-backend:rollback cinetrack-backend:latest" "$STUB_ACTIONS" && exit 22 ;;
  esac
  exit 0
}
case "$mode" in
  1) answer ;;
  recover)
    grep -q "tag cinetrack-backend:rollback cinetrack-backend:latest" "$STUB_ACTIONS" && answer
    exit 22 ;;
  *) exit 22 ;;
esac
STUB
chmod +x "$STUB_DIR/curl"

# Set here, not inside run_deploy: that runs in a command substitution, so any
# assignment it makes dies with the subshell.
ACTIONS="$WORK_DIR/actions.log"
MONITORING_DIR="$WORK_DIR/state/monitoring/prometheus"
MONITORING_METRICS="$WORK_DIR/monitoring.prom"
JOBS_DIR="$WORK_DIR/state/jobs"
JOBS_METRICS="$WORK_DIR/jobs.prom"

run_deploy() {
  local metrics="$WORK_DIR/metrics.prom"
  rm -f "$metrics" "$ACTIONS"
  touch "$ACTIONS"
  # Most cases below reuse one commit; only the ones about memory keep it.
  [[ "${KEEP_FAILED:-0}" == 1 ]] || rm -f "$WORK_DIR/state/auto_deploy.failed"
  PATH="$STUB_DIR:$PATH" \
  STUB_ACTIONS="$ACTIONS" \
  STUB_TARGET="$1" \
  STUB_SWAPS="${STUB_SWAPS:-1}" \
  STUB_COMPOSE_FAILS="${STUB_COMPOSE_FAILS:-}" \
  STUB_ASSET_MISSING="${STUB_ASSET_MISSING:-0}" \
  AUTO_DEPLOY_JOBS_METRICS_FILE="$JOBS_METRICS" \
  AUTO_DEPLOY_JOBS_WAIT="${JOBS_WAIT:-5}" \
  AUTO_DEPLOY_REPO_DIR="$REPO" \
  AUTO_DEPLOY_BRANCH="$1" \
  AUTO_DEPLOY_REPO_SLUG="owner/repo" \
  AUTO_DEPLOY_METRICS_FILE="$metrics" \
  AUTO_DEPLOY_STATE_DIR="$WORK_DIR/state" \
  AUTO_DEPLOY_BUILD_DIR="$WORK_DIR/state/build" \
  AUTO_DEPLOY_ENV_FILE="$WORK_DIR/env.prod" \
  AUTO_DEPLOY_VHOST_DEPLOYED="$WORK_DIR/vhost.deployed" \
  AUTO_DEPLOY_HEALTH_ATTEMPTS=2 \
  AUTO_DEPLOY_HEALTH_INTERVAL=0 \
  AUTO_DEPLOY_MONITORING_DIR="$MONITORING_DIR" \
  AUTO_DEPLOY_MONITORING_METRICS_FILE="$MONITORING_METRICS" \
  AUTO_DEPLOY_RELOAD_WAIT=0 \
  STUB_PROM_MOUNT="${STUB_PROM_MOUNT-$MONITORING_DIR}" \
  STUB_PROM_RUNNING="${STUB_PROM_RUNNING:-true}" \
  STUB_PROMTOOL_EXIT="${STUB_PROMTOOL_EXIT:-0}" \
  STUB_PROM_IMAGE="${STUB_PROM_IMAGE-prom/prometheus:running}" \
  STUB_PROM_RELOAD="${STUB_PROM_RELOAD:-1}" \
  STUB_LOGS_FAIL="${STUB_LOGS_FAIL:-0}" \
  STUB_DEPLOYED_REVISION="$2" \
  STUB_CHECKS_FILE="$3" \
  STUB_RUNS_FILE="${STUB_RUNS_FILE:-}" \
  STUB_STATUS_FILE="$4" \
  STUB_HEALTHY="$5" \
  STUB_EDGE_HEALTHY="${6:-1}" \
    "$ROOT_DIR/scripts/auto_deploy.sh" >/dev/null 2>&1 || true
  cat "$metrics" 2>/dev/null || true
}

state() { grep -F "state=\"$2\"" <<<"$1" | awk '{print $NF}' | head -1; }
is_state() { [[ "$(state "$1" "$2")" == "1" ]]; }

printf 'DATABASE_URL=x\n' > "$WORK_DIR/env.prod"
printf 'vhost\n' > "$WORK_DIR/vhost.deployed"

# `total_count` is written to match the array, because the script rejects a
# response where it does not — a truncated page could be hiding the failure.
checks_fixture() {
  local file="$1"; shift
  python3 - "$file" "$@" <<'PY'
import json, sys
path, *pairs = sys.argv[1:]
runs = []
for pair in pairs:
    # An optional fourth field is the check suite the run belongs to.
    name, status, conclusion, *suite = pair.split(":")
    run = {
        "name": name,
        "status": status,
        "conclusion": None if conclusion == "none" else conclusion,
    }
    if suite:
        run["check_suite"] = {"id": int(suite[0])}
    runs.append(run)
with open(path, "w") as fh:
    json.dump({"total_count": len(runs), "check_runs": runs}, fh)
PY
}

status_fixture() {
  local file="$1"; shift
  python3 - "$file" "$@" <<'PY'
import json, sys
path, *pairs = sys.argv[1:]
statuses = [{"context": c, "state": st} for c, st in (p.split(":") for p in pairs)]
with open(path, "w") as fh:
    json.dump({"state": "pending", "statuses": statuses}, fh)
PY
}

GREEN="$WORK_DIR/green.json"
checks_fixture "$GREEN" "CI Gate:completed:success" "Backend:completed:success"
RUNNING="$WORK_DIR/running.json"
checks_fixture "$RUNNING" "CI Gate:completed:success" "Backend:in_progress:none"
RED="$WORK_DIR/red.json"
checks_fixture "$RED" "CI Gate:completed:success" "Backend:completed:failure"
SKIPPED="$WORK_DIR/skipped.json"
checks_fixture "$SKIPPED" "CI Gate:completed:success" "Mobile:completed:skipped"
NO_CHECKS="$WORK_DIR/no_checks.json"
checks_fixture "$NO_CHECKS"

NO_STATUS="$WORK_DIR/no_status.json"
status_fixture "$NO_STATUS"
STATUS_RED="$WORK_DIR/status_red.json"
status_fixture "$STATUS_RED" "security/scan:failure"

MOBILE_RUNNING="$WORK_DIR/mobile_running.json"
checks_fixture "$MOBILE_RUNNING" "CI Gate:completed:success" "Mobile:in_progress:none"
MOBILE_FAILED="$WORK_DIR/mobile_failed.json"
checks_fixture "$MOBILE_FAILED" "CI Gate:completed:success" "Mobile:completed:failure"
ONLY_MOBILE="$WORK_DIR/only_mobile.json"
checks_fixture "$ONLY_MOBILE" "Mobile:completed:success"

API_DOWN="$WORK_DIR/api_down"
printf 'FAIL' > "$API_DOWN"
TRUNCATED="$WORK_DIR/truncated.json"
printf '{"total_count": 12, "check_runs": [{"name":"CI Gate","status":"completed","conclusion":"success"}]}' > "$TRUNCATED"

# Workflow runs for the commit: "event:path:check_suite_id" each.
runs_fixture() {
  local file="$1"; shift
  python3 - "$file" "$@" <<'PY'
import json, sys
path, *triples = sys.argv[1:]
runs = []
for triple in triples:
    event, workflow, suite = triple.split(":")
    runs.append({"event": event, "path": workflow, "check_suite_id": int(suite)})
with open(path, "w") as fh:
    json.dump({"total_count": len(runs), "workflow_runs": runs}, fh)
PY
}

UPDATER_FAILED="$WORK_DIR/updater_failed.json"
checks_fixture "$UPDATER_FAILED" "CI Gate:completed:success:1" "Backend:completed:success:1" \
  "Dependabot:completed:failure:2"
UPDATER_RUNS="$WORK_DIR/updater_runs.json"
runs_fixture "$UPDATER_RUNS" "push:.github/workflows/ci.yml:1" \
  "dynamic:dynamic/dependabot/dependabot-updates:2"
DYNAMIC_OTHER_RUNS="$WORK_DIR/dynamic_other_runs.json"
runs_fixture "$DYNAMIC_OTHER_RUNS" "push:.github/workflows/ci.yml:1" \
  "dynamic:dynamic/github-code-scanning/codeql:2"
TRUNCATED_RUNS="$WORK_DIR/truncated_runs.json"
printf '{"total_count": 9, "workflow_runs": []}' > "$TRUNCATED_RUNS"

# ── An untested commit is not a passing one ─────────────────────────────
#
# Zero check runs is the case that must not be read as consent. It is what a
# commit looks like in the seconds before CI starts.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$NO_CHECKS" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "a commit with no CI results is not deployed"
else
  fail "a commit with no CI results was treated as deployable"
fi
if ! grep -q "build" "$ACTIONS"; then
  pass "nothing was built for an unchecked commit"
else
  fail "an unchecked commit reached the build step"
fi

# ── CI still running is not CI passed ───────────────────────────────────
out="$(run_deploy "$CODE_ONLY" "$BASE" "$RUNNING" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "a commit with CI in progress waits"
else
  fail "a commit was deployed while CI was still running"
fi

# ── A failing check blocks ──────────────────────────────────────────────
out="$(run_deploy "$CODE_ONLY" "$BASE" "$RED" "$NO_STATUS" 1)"
if is_state "$out" blocked_ci; then
  pass "a failed check blocks the deploy"
else
  fail "a failed check did not block the deploy"
fi

# ── Dependabot's updater does not speak for the revision ────────────────
#
# Its job lands among the commit's check runs and fails whenever it cannot
# open a pull request; on 2026-10-25 that held a green main back for hours.
out="$(STUB_RUNS_FILE="$UPDATER_RUNS" run_deploy "$CODE_ONLY" "$BASE" "$UPDATER_FAILED" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "a failed Dependabot update job does not block a green revision"
else
  fail "a failed Dependabot update job blocked the deploy: $(grep ' 1$' <<<"$out" | head -1)"
fi

# Only the updater is set aside: another dynamic workflow failing the same
# check is still a failure.
out="$(STUB_RUNS_FILE="$DYNAMIC_OTHER_RUNS" run_deploy "$CODE_ONLY" "$BASE" "$UPDATER_FAILED" "$NO_STATUS" 1)"
if is_state "$out" blocked_ci; then
  pass "a failure from any other dynamic workflow still blocks"
else
  fail "a failure from a non-Dependabot dynamic workflow was ignored"
fi

# Without the run list the updater cannot be told apart, so nothing is decided.
out="$(STUB_RUNS_FILE="$API_DOWN" run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" blocked_api; then
  pass "an unreadable workflow-run list blocks rather than guesses"
else
  fail "the deploy went ahead without the workflow-run list"
fi
out="$(STUB_RUNS_FILE="$TRUNCATED_RUNS" run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" blocked_api; then
  pass "a partial workflow-run list blocks rather than guesses"
else
  fail "the deploy decided on a partial workflow-run list"
fi

# ── A failing commit status blocks too ──────────────────────────────────
#
# Third-party scanners report through the older status API, which the check-run
# query cannot see at all.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$STATUS_RED" 1)"
if is_state "$out" blocked_ci; then
  pass "a failing commit status blocks even when every check run passed"
else
  fail "a failing commit status was ignored"
fi

# ── An empty status list must not deadlock ──────────────────────────────
#
# GitHub reports the combined state of no statuses as `pending`. Treating that
# as a verdict would block every deploy forever, which is a failure that looks
# exactly like working correctly.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "no commit statuses does not block a green commit"
else
  fail "a green commit was blocked by an empty status list"
fi

# ── `skipped` and `neutral` are passes ──────────────────────────────────
out="$(run_deploy "$CODE_ONLY" "$BASE" "$SKIPPED" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "a skipped job does not count as a failure"
else
  fail "a skipped job was treated as a failure"
fi

# ── Already deployed is not a deploy ────────────────────────────────────
out="$(run_deploy "$CODE_ONLY" "$CODE_ONLY" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" idle; then
  pass "the deployed revision is left alone"
else
  fail "the currently deployed revision was redeployed"
fi

# ── A vhost change is refused, not half-applied ─────────────────────────
#
# nginx config is not in any image. Shipping the images alone leaves the edge
# on the old behaviour while the site looks updated.
printf 'a different vhost\n' > "$WORK_DIR/vhost.deployed"
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" blocked_nginx; then
  pass "a revision needing a vhost change is refused"
else
  fail "a vhost change was silently skipped"
fi
printf 'vhost\n' > "$WORK_DIR/vhost.deployed"

# ── A bad deploy with no schema change is put back ──────────────────────
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" recover)"
if is_state "$out" rolled_back; then
  pass "an unhealthy deploy without migrations rolls back"
else
  fail "an unhealthy deploy without migrations did not roll back"
fi
if grep -q "tag cinetrack-backend:rollback cinetrack-backend:latest" "$ACTIONS"; then
  pass "the saved image was actually restored"
else
  fail "rollback was reported but the image was never restored"
fi

# ── A rollback that does not help is not called a success ───────────────
#
# The images went back and the site is still down, so the problem was never in
# the image. Reporting `rolled_back` here would close the alert on an outage
# that is still happening.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 0)"
if is_state "$out" stuck; then
  pass "a rollback that does not restore health reports stuck"
else
  fail "a rollback that left the site down was reported as recovered"
fi

# ── A bad deploy that migrated is left alone ────────────────────────────
#
# The old binary refuses to start against a schema carrying a migration it does
# not know, so putting it back turns a broken site into one that will not boot.
out="$(run_deploy "$WITH_MIGRATION" "$CODE_ONLY" "$GREEN" "$NO_STATUS" 0)"
if is_state "$out" stuck; then
  pass "an unhealthy deploy that applied a migration reports stuck"
else
  fail "an unhealthy deploy that applied a migration did not report stuck"
fi
if ! grep -q "tag cinetrack-backend:rollback cinetrack-backend:latest" "$ACTIONS"; then
  pass "no rollback was attempted into a migrated schema"
else
  fail "it rolled back into a migrated schema, which cannot start"
fi

# ── An edge failure is not an image failure ─────────────────────────────
#
# The containers answer on their own ports; only the public URL is down, which
# means nginx or Cloudflare. Rolling back would revert a working release and
# fix nothing, so this must report rather than repair.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1 0)"
if is_state "$out" edge_unhealthy; then
  pass "a healthy release behind a broken edge is reported, not rolled back"
else
  fail "an edge failure was misread as a bad release"
fi
if ! grep -q "tag cinetrack-backend:rollback cinetrack-backend:latest" "$ACTIONS"; then
  pass "no rollback was attempted for an edge failure"
else
  fail "a good release was rolled back because the edge was down"
fi

# ── A check that cannot speak for the artifacts does not hold them up ───
#
# The mobile app ships through EAS and the Play Store, never through this host,
# and a revision that touches no mobile file cannot change what its build
# produces. Waiting on it delays a web deploy for a verdict about something
# else entirely.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$MOBILE_RUNNING" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "a still-running mobile build does not delay a web-only revision"
else
  fail "a web-only revision waited on a mobile build"
fi

# Waiving covers failure too: a result that cannot bear on these artifacts is
# not evidence about them in either direction, and this job has failed on
# Expo's release schedule rather than on anything in the repository.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$MOBILE_FAILED" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "a failing mobile build does not block a web-only revision"
else
  fail "a web-only revision was blocked by a mobile failure"
fi

# ── But it holds them up the moment it is relevant ──────────────────────
out="$(run_deploy "$TOUCHES_MOBILE" "$CODE_ONLY" "$MOBILE_RUNNING" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "a revision touching mobile/ waits for the mobile build again"
else
  fail "a revision touching mobile/ skipped its own build"
fi

out="$(run_deploy "$TOUCHES_MOBILE" "$CODE_ONLY" "$MOBILE_FAILED" "$NO_STATUS" 1)"
if is_state "$out" blocked_ci; then
  pass "a revision touching mobile/ is blocked by a failing mobile build"
else
  fail "a revision touching mobile/ ignored its own failing build"
fi

# ── Waiving everything is not approval ──────────────────────────────────
#
# If the only check present is one that gets waived, nothing examined this
# revision at all, and that must read the same as having no checks.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$ONLY_MOBILE" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "a revision whose only check was waived is not deployed"
else
  fail "a revision deployed with every check waived"
fi

# ── An unknown starting point waives nothing ────────────────────────────
#
# Without a previous revision there is no range to test paths against, so
# relevance cannot be established and nothing is skipped.
out="$(run_deploy "$CODE_ONLY" "" "$MOBILE_RUNNING" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "nothing is waived when the deployed revision is unknown"
else
  fail "a check was waived without a range to justify it"
fi

# ── An unreadable API is not a pass ─────────────────────────────────────
#
# Anonymous calls are rate limited. When the answer cannot be obtained, the
# commit is unverified, and unverified never ships.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$API_DOWN" "$NO_STATUS" 1)"
if is_state "$out" blocked_api; then
  pass "an unreadable GitHub API blocks the deploy"
else
  fail "a deploy went ahead without being able to read CI results"
fi

out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$API_DOWN" 1)"
if is_state "$out" blocked_api; then
  pass "an unreadable status API blocks the deploy"
else
  fail "a deploy went ahead without being able to read commit statuses"
fi

# ── A truncated page is not a verdict ───────────────────────────────────
#
# Twelve checks exist and one came back. The eleven missing could be the
# failing ones, so the visible subset must not be mistaken for the whole.
out="$(run_deploy "$CODE_ONLY" "$BASE" "$TRUNCATED" "$NO_STATUS" 1)"
if is_state "$out" blocked_api; then
  pass "a partial check-run page is refused rather than judged"
else
  fail "a deploy was approved on an incomplete list of checks"
fi

# ── An unknown starting point keeps the rollback path closed ────────────
#
# Without a known previous revision there is no way to tell whether schema
# moved, and guessing "it did not" is the guess that cannot be recovered from.
out="$(run_deploy "$CODE_ONLY" "" "$GREEN" "$NO_STATUS" 0)"
if is_state "$out" stuck; then
  pass "an unknown deployed revision is treated as unsafe to roll back"
else
  fail "an unknown deployed revision was rolled back on a guess"
fi

# A release is only healthy if the product works, not if the process answers.
#
# The probes defaulted to `/api/health`, which is liveness: it reports from the
# process and never touches PostgreSQL. A backend that starts and then loses the
# database passes it, so a release that could serve nobody was recorded as
# deployed. Readiness asks the database.
DEPLOY_SCRIPT="$ROOT_DIR/scripts/auto_deploy.sh"
for variable in LOCAL_BACKEND_URL PUBLIC_HEALTH_URL; do
  if grep -qE "^$variable=.*/api/health\"" "$DEPLOY_SCRIPT"; then
    fail "$variable still defaults to liveness; a backend that cannot reach the database would pass"
  elif grep -qE "^$variable=.*/api/health/ready" "$DEPLOY_SCRIPT"; then
    pass "$variable probes readiness, not just the process"
  else
    fail "$variable does not probe readiness"
  fi
done

# A release verdict must exist and must be a real pass.
#
# M13. The gate accepted any non-empty set of good verdicts, so a window where
# only a scanner had registered read as approval. These two fixtures are the
# shapes that used to pass and must not.
ONLY_SCANNER="$WORK_DIR/only-scanner.json"
checks_fixture "$ONLY_SCANNER" "Secret Scan:completed:success"
out="$(run_deploy "$CODE_ONLY" "$BASE" "$ONLY_SCANNER" "$NO_STATUS" 1)"
if is_state "$out" waiting_ci; then
  pass "a green set without the release verdict does not ship"
else
  fail "a green set without the release verdict was accepted"
fi

SKIPPED_GATE="$WORK_DIR/skipped-gate.json"
checks_fixture "$SKIPPED_GATE" "CI Gate:completed:skipped" "Backend:completed:success"
out="$(run_deploy "$CODE_ONLY" "$BASE" "$SKIPPED_GATE" "$NO_STATUS" 1)"
if is_state "$out" blocked_ci; then
  pass "a skipped release verdict does not ship"
else
  fail "a skipped release verdict was accepted"
fi

# ── Prometheus follows the revision in production ──────────────────────
#
# It used to mount its files one at a time from the working checkout, and a file
# bind mount keeps the inode it started with: eight alerts were merged and never
# loaded. The sync is the one writer of the directory Prometheus now mounts.
sync_success() { awk '$1 == "cinetrack_monitoring_sync_success" {print $2}' "$MONITORING_METRICS" 2>/dev/null; }
rules_on_disk() { cat "$MONITORING_DIR/cinetrack-alerts.yml" 2>/dev/null; }
reloads() { grep -c 'kill --signal HUP' "$ACTIONS" || true; }

rm -rf "$MONITORING_DIR" "$MONITORING_METRICS"
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(rules_on_disk)" == *"base rules"* && "$(reloads)" == 1 && "$(sync_success)" == 1 ]]; then
  pass "the first sync installs the running revision's rules and reloads Prometheus"
else
  fail "first sync: rules='$(rules_on_disk)' reloads=$(reloads) success=$(sync_success)"
fi

run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(reloads)" == 0 && "$(sync_success)" == 1 ]]; then
  pass "an unchanged configuration is not reloaded again"
else
  fail "unchanged sync: reloads=$(reloads) success=$(sync_success)"
fi

# A deploy that waits on CI must not put the next revision's rules in front of
# the revision that is still the one running.
run_deploy "$RULES_CHANGED" "$BASE" "$NO_CHECKS" "$NO_STATUS" 1 >/dev/null
if [[ "$(rules_on_disk)" == *"base rules"* && "$(sync_success)" == 1 ]]; then
  pass "monitoring follows the running revision, not the one waiting on CI"
else
  fail "waiting deploy synced ahead of production: rules='$(rules_on_disk)'"
fi

# The rules are checked by the promtool of the image Prometheus runs. A copy of
# the compose file's pin used to sit here and fell a release behind it.
rm -rf "$MONITORING_DIR"
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if grep -q -- '--entrypoint promtool prom/prometheus:running check rules' "$ACTIONS"; then
  pass "rules are checked with the promtool Prometheus is running"
else
  fail "promtool did not come from the running image: $(grep promtool "$ACTIONS" || true)"
fi

rm -rf "$MONITORING_DIR"
STUB_PROM_IMAGE="" run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ -z "$(rules_on_disk)" && "$(sync_success)" == 0 ]]; then
  pass "rules are not installed when nothing says which promtool would load them"
else
  fail "unknown Prometheus image: rules='$(rules_on_disk)' success=$(sync_success)"
fi

run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
STUB_PROMTOOL_EXIT=1 run_deploy "$RULES_CHANGED" "$RULES_CHANGED" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(rules_on_disk)" == *"base rules"* && "$(reloads)" == 0 && "$(sync_success)" == 0 ]]; then
  pass "rules that fail promtool are not installed, and the failure is reported"
else
  fail "invalid rules: rules='$(rules_on_disk)' reloads=$(reloads) success=$(sync_success)"
fi

STUB_PROM_RELOAD=0 run_deploy "$RULES_CHANGED" "$RULES_CHANGED" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(sync_success)" == 0 ]]; then
  pass "a reload Prometheus rejects is reported as a failed sync"
else
  fail "a rejected reload was reported as success"
fi

rm -rf "$MONITORING_DIR"
STUB_PROM_MOUNT="" run_deploy "$RULES_CHANGED" "$RULES_CHANGED" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(sync_success)" == 0 ]]; then
  pass "a Prometheus that does not mount the synced directory is reported, not trusted"
else
  fail "a container on the old file mounts was reported as synced"
fi

# Run again on the same revision: nothing changed, so nothing is reloaded, and
# a Prometheus that is not running must still not count as synced.
STUB_PROM_RUNNING=false run_deploy "$RULES_CHANGED" "$RULES_CHANGED" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(sync_success)" == 0 ]]; then
  pass "a stopped Prometheus is not reported as running the synced rules"
else
  fail "a stopped Prometheus was reported as synced"
fi

# ── The outgoing backend's log survives the swap ────────────────────────
#
# Docker deletes a container's log with the container, and every deploy
# replaces it. A failure the backend logged and carried on past for seven weeks
# left nothing behind for exactly that reason.
LOG_DIR="$WORK_DIR/state/logs"
rm -rf "$LOG_DIR"
mkdir -p "$LOG_DIR"
for day in $(seq -w 1 31); do : > "$LOG_DIR/backend-202601${day}T000000Z-oldoldol.log.gz"; done
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
archived="$(find "$LOG_DIR" -name "backend-*-${BASE:0:8}.log.gz" | head -1)"
if is_state "$out" deployed && [[ -n "$archived" ]] \
    && gzip -dc "$archived" | grep -q "backend log before the swap"; then
  pass "the outgoing backend's log is archived before the container is replaced"
else
  fail "no archive of the outgoing backend's log: '$archived'"
fi
if [[ -n "$archived" && "$(stat -c %a "$archived")" == 600 ]]; then
  pass "an archived log is readable by its owner only"
else
  fail "archived log mode: $(stat -c %a "$archived" 2>/dev/null)"
fi
kept="$(find "$LOG_DIR" -name 'backend-*.log.gz' | wc -l)"
if [[ "$kept" == 30 && ! -e "$LOG_DIR/backend-20260101T000000Z-oldoldol.log.gz" \
    && ! -e "$LOG_DIR/backend-20260102T000000Z-oldoldol.log.gz" ]]; then
  pass "only the newest thirty logs are kept"
else
  fail "archive pruning kept $kept logs"
fi
out="$(STUB_LOGS_FAIL=1 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "a log that cannot be archived does not stop the deploy"
else
  fail "a failed log archive blocked the deploy"
fi

# A run started while another holds the lock leaves it alone: no build, no
# compose, no metrics — the worktree the first run is building from survives.
mkdir -p "$WORK_DIR/state"
exec {held_lock}>"$WORK_DIR/state/auto_deploy.lock"
flock -n "$held_lock"
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
exec {held_lock}>&-
if [[ -z "$out" && ! -s "$ACTIONS" ]]; then
  pass "a second run waits out the one holding the lock instead of racing it"
else
  fail "a run started during another deployed anyway: '$out' / $(tr '\n' ' ' < "$ACTIONS")"
fi
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" deployed; then
  pass "the lock is free again once the other run ends"
else
  fail "a released lock still blocked the next run"
fi

# ── A release is the page and its bundle, on the revision asked for ─────
out="$(STUB_ASSET_MISSING=1 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" rolled_back; then
  pass "a page whose script is missing is not a healthy release"
else
  fail "a release without its script was accepted: $(grep ' 1$' <<<"$out" | head -1)"
fi

out="$(STUB_SWAPS=0 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" rolled_back; then
  pass "healthy containers on the old revision are not a deploy"
else
  fail "the old revision was reported as the new one: $(grep ' 1$' <<<"$out" | head -1)"
fi

# `compose up` fails when a container cannot start. Under `set -e` that ended
# the script on the spot, before the rollback.
out="$(STUB_COMPOSE_FAILS=" up -d" run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" recover)"
if is_state "$out" rolled_back; then
  pass "a container that cannot start is rolled back"
else
  fail "a failed start skipped the rollback: $(grep ' 1$' <<<"$out" | head -1)"
fi

# What is saved for the rollback is what runs, not whatever `:latest` names.
if grep -q 'tag sha256:running-cinetrack-backend-1 cinetrack-backend:rollback' "$ACTIONS"; then
  pass "the rollback image is the one the container runs"
else
  fail "the rollback image did not come from the container: $(grep ':rollback$' "$ACTIONS")"
fi

out="$(STUB_COMPOSE_FAILS="build backend frontend" run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" failed && ! grep -q ' up -d$' "$ACTIONS"; then
  pass "a build that breaks is reported and replaces nothing"
else
  fail "a broken build was not reported: $(grep ' 1$' <<<"$out" | head -1)"
fi
out="$(STUB_COMPOSE_FAILS="run --rm migrate" run_deploy "$WITH_MIGRATION" "$CODE_ONLY" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" failed && ! grep -q ' up -d$' "$ACTIONS"; then
  pass "a migration that fails is reported and replaces nothing"
else
  fail "a failed migration was not reported: $(grep ' 1$' <<<"$out" | head -1)"
fi

# ── The same bad commit is not shipped twice ────────────────────────────
#
# Cron comes back in ten minutes, the commit is still green, and each attempt
# takes production down for as long as the health check waits.
run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" recover >/dev/null
out="$(KEEP_FAILED=1 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" rolled_back && ! grep -q build "$ACTIONS"; then
  pass "a revision that was rolled back is not tried again"
else
  fail "a rolled back revision was deployed again: $(grep ' 1$' <<<"$out" | head -1)"
fi
out="$(KEEP_FAILED=1 run_deploy "$WITH_MIGRATION" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" deployed && [[ ! -e "$WORK_DIR/state/auto_deploy.failed" ]]; then
  pass "the next commit is deployed and clears the record"
else
  fail "a new commit did not get past an old failure"
fi

# Containers left on a broken revision are not `idle` because the revision
# matches; the alert has to stay until they answer.
run_deploy "$WITH_MIGRATION" "$CODE_ONLY" "$GREEN" "$NO_STATUS" 0 >/dev/null
out="$(KEEP_FAILED=1 run_deploy "$WITH_MIGRATION" "$WITH_MIGRATION" "$GREEN" "$NO_STATUS" 0)"
if is_state "$out" stuck; then
  pass "a stuck release stays stuck on the next run"
else
  fail "a stuck release turned into: $(grep ' 1$' <<<"$out" | head -1)"
fi
out="$(KEEP_FAILED=1 run_deploy "$WITH_MIGRATION" "$WITH_MIGRATION" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" idle; then
  pass "a stuck release that a person repaired goes back to idle"
else
  fail "a repaired release is still reported as failed"
fi

# ── Cron runs the release that is live ──────────────────────────────────
#
# Nine scheduled scripts ran from a checkout no deploy ever updated.
jobs_success() { awk '$1 == "cinetrack_jobs_release_success" {print $2}' "$JOBS_METRICS" 2>/dev/null; }
run_job() { CINETRACK_JOBS_DIR="$JOBS_DIR" "$JOBS_DIR/current/scripts/run_job.sh" "$@"; }
reset_jobs() {
  [[ -d "$JOBS_DIR" ]] && chmod -R u+w "$JOBS_DIR"
  rm -rf "$JOBS_DIR" "$JOBS_METRICS"
}

reset_jobs
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(run_job hydrate_tmdb_catalog.sh)" == base && "$(jobs_success)" == 1 ]]; then
  pass "the first run gives cron the revision in production"
else
  fail "no jobs release after the first run"
fi

out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" deployed && [[ "$(run_job hydrate_tmdb_catalog.sh)" == code-only \
    && "$(sed -n 's/^revision=//p' "$JOBS_DIR/current/RELEASE")" == "$CODE_ONLY" ]]; then
  pass "a successful deploy moves the scheduled jobs with it"
else
  fail "the jobs run '$(run_job hydrate_tmdb_catalog.sh)' after a deploy"
fi
if [[ "$(run_job sync_tmdb_catalog.py | head -1)" == "code-only $REPO/.env.prod" ]] \
    && [[ -z "$(find "$JOBS_DIR" -name '.env*')" ]]; then
  pass "a job reads its settings from the one file that holds them"
else
  fail "the jobs release changed where settings come from"
fi

reset_jobs
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
out="$(run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" recover)"
if is_state "$out" rolled_back && [[ "$(run_job hydrate_tmdb_catalog.sh)" == base && "$(jobs_success)" == 1 ]]; then
  pass "a deploy that rolls back leaves the jobs on the revision it returned to"
else
  fail "after a rollback the jobs run '$(run_job hydrate_tmdb_catalog.sh)'"
fi

out="$(run_deploy "$JOB_BROKEN" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" failed && ! grep -q build "$ACTIONS" \
    && [[ "$(run_job hydrate_tmdb_catalog.sh)" == base ]]; then
  pass "a job this host cannot run stops the deploy before it starts"
else
  fail "a release with a broken job went out: $(grep ' 1$' <<<"$out" | head -1)"
fi

# Put back by hand: the containers say the old revision, so cron follows.
run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
if [[ "$(run_job hydrate_tmdb_catalog.sh)" == base ]]; then
  pass "the jobs follow containers that were put back by hand"
else
  fail "containers and jobs run different revisions after a manual rollback"
fi

# ── A running import keeps its files, and is never cut off ──────────────
reset_jobs
run_deploy "$BASE" "$BASE" "$GREEN" "$NO_STATUS" 1 >/dev/null
IMPORT_GATE="$WORK_DIR/gate" run_job sync_tmdb_catalog.py > "$WORK_DIR/import.log" &
import_pid=$!
for _ in $(seq 100); do [[ -s "$WORK_DIR/import.log" ]] && break; sleep 0.05; done
out="$(JOBS_WAIT=0 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
if is_state "$out" waiting_jobs && ! grep -qE ' up -d$|migrate' "$ACTIONS" && kill -0 "$import_pid"; then
  pass "a deploy leaves the containers alone while an import runs"
else
  fail "a deploy went ahead during an import: $(grep ' 1$' <<<"$out" | head -1)"
fi
( sleep 1; touch "$WORK_DIR/gate" ) &
out="$(JOBS_WAIT=30 run_deploy "$CODE_ONLY" "$BASE" "$GREEN" "$NO_STATUS" 1)"
wait "$import_pid" && import_status=0 || import_status=$?
if is_state "$out" deployed && [[ "$import_status" == 0 \
    && "$(cut -d' ' -f1 "$WORK_DIR/import.log" | sort -u)" == base ]]; then
  pass "it waits for the import, which saw one release from start to end"
else
  fail "the import ended with $import_status and saw: $(tr '\n' ' ' < "$WORK_DIR/import.log")"
fi

# A job that starts while a deploy holds the lock runs the release that wins.
exec {held_lock}<>"$JOBS_DIR/activity.lock"
flock -x "$held_lock"
run_job hydrate_tmdb_catalog.sh > "$WORK_DIR/late.log" {held_lock}>&- &
late_pid=$!
sleep 0.3
[[ -s "$WORK_DIR/late.log" ]] && fail "a job started in the middle of a deploy"
ln -sfn "releases/$BASE" "$JOBS_DIR/.current.new" && mv -T "$JOBS_DIR/.current.new" "$JOBS_DIR/current"
exec {held_lock}>&-
wait "$late_pid" || true
if [[ "$(cat "$WORK_DIR/late.log")" == base ]]; then
  pass "a job that waited for a deploy runs the release that is live afterwards"
else
  fail "a job that waited ran '$(cat "$WORK_DIR/late.log")'"
fi

if (( $(find "$JOBS_DIR/releases" -mindepth 1 -maxdepth 1 | wc -l) == 2 )); then
  pass "the live release and the one before it are kept, nothing else"
else
  fail "releases on disk: $(find "$JOBS_DIR/releases" -mindepth 1 -maxdepth 1 -printf '%f ')"
fi
if run_job ../../../etc/passwd >/dev/null 2>&1; then
  fail "run_job.sh started something that is not a scheduled job"
else
  pass "only the scheduled jobs can be started"
fi

if (( FAILURES > 0 )); then
  printf '\n%d contract(s) failed\n' "$FAILURES"
  exit 1
fi
printf '\nall auto-deploy contracts hold\n'
