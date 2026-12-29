#!/usr/bin/env bash
# Deploy `main` to production when CI has passed, and undo it when it breaks.
#
# `check_deploy_drift.sh` measures the gap between `main` and production but
# deliberately does not close it. This closes it, without giving up the property
# that made deploying manual in the first place: there is still no GitHub
# Actions deploy workflow and no inbound path to the VPS. This runs *here*, from
# cron, and pulls. A compromised build action still cannot reach production; it
# can only produce a commit, which must then pass CI to be picked up.
#
# The repository is public, so everything this needs is a public read: the
# fetch is anonymous and so are the two GitHub API calls. It deliberately does
# not use `gh`, whose stored token carries `admin:org`, `repo` and `workflow`
# scopes — an unattended deploy path should not have a credential sitting in it
# that can write anything, when what it actually needs is two GETs.
#
# # What it will not ship
#
# Anything CI has not finished, has failed, or has not checked at all. Zero
# check runs is "not tested yet", never "nothing to object to" — that
# distinction is the whole gate.
#
# # What it cannot undo
#
# Images roll back by tag. Schema does not. Migrations run forward only and
# `ensure_migrations_current` refuses to start a binary against a database
# carrying a migration it does not know, so restoring the old image after a
# migration would replace a broken application with one that will not boot.
#
# When a failed deploy included a migration this stops and alerts instead of
# rolling back. Broken and running is recoverable by a person; broken and
# refusing to start at 03:00 is worse.
#
# The nginx vhost is not in any image and needs root to install, so a revision
# that changes it is refused rather than half-deployed. That reload is shared
# with every other site on this host, which is not a blast radius to take
# unattended.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="${AUTO_DEPLOY_REPO_DIR:-$(cd "$SCRIPT_DIR/.." && pwd)}"
STATE_DIR="${AUTO_DEPLOY_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/cinetrack}"
METRICS_FILE="${AUTO_DEPLOY_METRICS_FILE:-$STATE_DIR/auto_deploy.prom}"
LOG_ARCHIVE_DIR="${AUTO_DEPLOY_LOG_ARCHIVE_DIR:-$STATE_DIR/logs}"
LOG_ARCHIVE_KEEP="${AUTO_DEPLOY_LOG_ARCHIVE_KEEP:-30}"
BRANCH="${AUTO_DEPLOY_BRANCH:-origin/main}"
ENV_FILE="${AUTO_DEPLOY_ENV_FILE:-$REPO_DIR/.env.prod}"
# Two different questions, and conflating them causes the wrong repair.
#
# The local ports are the containers answering for themselves; that is what a
# rollback can fix. The public URL additionally crosses nginx and Cloudflare,
# neither of which is in any image — if that fails while the containers are
# fine, replacing the images reverts a good release and repairs nothing.
#
# Readiness, not liveness. `/api/health` answers from the process and says only
# that it is running; `/api/health/ready` asks the database. A backend that
# starts and then cannot reach PostgreSQL serves nothing a member wants and
# still passes liveness, so a release like that was reported as deployed.
#
# Liveness stays the container's own healthcheck, deliberately: a probe that
# fails when the database is down would restart-loop the API during a database
# incident, which repairs nothing and removes the logs.
LOCAL_BACKEND_URL="${AUTO_DEPLOY_LOCAL_BACKEND_URL:-http://127.0.0.1:8090/api/health/ready}"
LOCAL_FRONTEND_URL="${AUTO_DEPLOY_LOCAL_FRONTEND_URL:-http://127.0.0.1:8091/}"
PUBLIC_HEALTH_URL="${AUTO_DEPLOY_HEALTH_URL:-https://vazute.com/api/health/ready}"
VHOST_DEPLOYED="${AUTO_DEPLOY_VHOST_DEPLOYED:-/etc/nginx/sites-available/vazute.com}"
# Resolved from the remote rather than written with gh's `{owner}/{repo}`
# placeholders: those are expanded by shelling out to git in the *current*
# directory, and cron runs this from $HOME. The placeholder form failed closed
# — it reported no CI results and therefore never deployed anything — which is
# the safe direction to be wrong in, and completely useless.
REPO_SLUG="${AUTO_DEPLOY_REPO_SLUG:-}"
# The build tree. Never the working checkout: that sits on whatever branch is
# being worked on, and merging under it would move somebody's branch. A
# detached worktree also means a half-edited file cannot reach an image.
BUILD_DIR="${AUTO_DEPLOY_BUILD_DIR:-$STATE_DIR/build}"
# Where Prometheus reads its configuration and alert rules from, as a mounted
# directory (see `sync_monitoring`). Like the build tree, never the working
# checkout.
MONITORING_DIR="${AUTO_DEPLOY_MONITORING_DIR:-$STATE_DIR/monitoring/prometheus}"
MONITORING_METRICS_FILE="${AUTO_DEPLOY_MONITORING_METRICS_FILE:-$STATE_DIR/monitoring_sync.prom}"
PROMETHEUS_CONTAINER="${AUTO_DEPLOY_PROMETHEUS_CONTAINER:-cinetrack-monitoring-prometheus-1}"
# Rules are validated by the promtool in the image Prometheus is running, so
# by the version that will load them. This used to be a copy of the pin in
# docker-compose.monitoring.yml, and it was a release behind the first time
# Dependabot bumped that file (2026-11-01).
PROMTOOL_IMAGE="${AUTO_DEPLOY_PROMTOOL_IMAGE:-}"
MONITORING_FILES=(prometheus.yml cinetrack-alerts.yml)
# What cron runs: one immutable copy of the repository per revision, and a
# `current` link that moves when a deploy succeeds. See `scripts/run_job.sh`.
JOBS_DIR="${AUTO_DEPLOY_JOBS_DIR:-$STATE_DIR/jobs}"
JOBS_METRICS_FILE="${AUTO_DEPLOY_JOBS_METRICS_FILE:-$STATE_DIR/jobs_release.prom}"
# How long a deploy waits for a running job before it leaves the release for the
# next run. The daily import takes about five minutes.
JOBS_WAIT="${AUTO_DEPLOY_JOBS_WAIT:-900}"
SCHEDULED_JOBS=(
  auto_deploy.sh backup_restore_drill.sh backup_to_r2.sh check_deploy_drift.sh
  hydrate_tmdb_catalog.sh indexnow_submit.py monitoring_watchdog.sh
  sync_release_schedules.sh sync_tmdb_catalog.py
)
# The last revision that shipped and failed. Without it the next run, ten
# minutes later, finds the same green commit and takes production down again.
FAILED_FILE="$STATE_DIR/auto_deploy.failed"

# Checks that cannot speak for what this deploys.
#
# The mobile app ships through EAS and the Play Store, never through this host.
# `check_deploy_drift.sh` already encodes that fact by measuring each artifact
# against the paths that affect it, and the same reasoning applies to the gate:
# a React Native build says nothing about a backend or frontend image. The two
# clients share their encryption implementation by copy rather than by import,
# so no change outside `mobile/` can alter what the mobile build produces.
#
# This does not change what CI verifies. `main` still gets its native build on
# every push; the web deploy simply stops waiting on it. Waived only when the
# revision range touches none of the check's own paths — touch `mobile/` and it
# is required again, whether it is pending or failing.
#
# Waiving covers failure as well as pending on purpose. A check that cannot bear
# on the artifacts is not evidence about them in either direction, and the
# mobile job has a documented history of failing on Expo's release schedule
# rather than on anything in this repository. Blocking every web deploy on that
# would hand an outside party a switch over this pipeline.
WAIVABLE_CHECKS=("Mobile")
# Read through `declare -n` below, which ShellCheck cannot follow.
# shellcheck disable=SC2034
Mobile_paths=(mobile/ .github/workflows/ci.yml)
HEALTH_ATTEMPTS="${AUTO_DEPLOY_HEALTH_ATTEMPTS:-30}"
HEALTH_INTERVAL="${AUTO_DEPLOY_HEALTH_INTERVAL:-4}"

# `--dry-run` runs every check and reports the decision without touching
# production or writing metrics. It is how this gets verified against the real
# repository and the real CI results before it is ever allowed to run itself.
DRY_RUN=0
[[ "${1:-}" == "--dry-run" ]] && DRY_RUN=1

mkdir -p "$STATE_DIR"

say() { printf '[%s] %s\n' "$(date -u +%FT%TZ)" "$1" >&2; }

# One run at a time, whoever starts it. Cron already wraps this in `flock -n`,
# but a run started by hand skipped that, and two runs share one build worktree:
# the second removes it from under the first's build. Held on its own file —
# not cron's — so the cron wrapper's lock does not refuse its own child. A dry
# run reads nothing the lock protects, so it does not wait for one.
if (( DRY_RUN == 0 )); then
  exec {deploy_lock}>"$STATE_DIR/auto_deploy.lock"
  if ! flock -n "$deploy_lock"; then
    say "another deploy run is in progress; leaving it to finish"
    exit 0
  fi
fi

# Emitted for the node exporter textfile collector that already serves
# `deploy_drift.prom`, so a deploy that fails overnight raises an alert instead
# of waiting to be found in a log file.
#
# Every state is written every run, including the zeros. A series that only
# appears when it is true cannot be alerted on with `== 1` without also
# alerting the moment it goes away.
STATES=(idle deployed waiting_ci blocked_ci blocked_nginx rolled_back stuck edge_unhealthy blocked_api waiting_jobs failed)
REPORTED=0
report() {
  REPORTED=1
  local current="$1" revision="${2:-}"
  local tmp
  tmp="$(mktemp "${METRICS_FILE}.XXXXXX")"
  {
    printf '# HELP cinetrack_auto_deploy_state What the last auto-deploy run concluded.\n'
    printf '# TYPE cinetrack_auto_deploy_state gauge\n'
    local state
    for state in "${STATES[@]}"; do
      printf 'cinetrack_auto_deploy_state{state="%s"} %s\n' \
        "$state" "$([[ "$state" == "$current" ]] && echo 1 || echo 0)"
    done
    printf '# HELP cinetrack_auto_deploy_run_timestamp_seconds When auto-deploy last ran.\n'
    printf '# TYPE cinetrack_auto_deploy_run_timestamp_seconds gauge\n'
    printf 'cinetrack_auto_deploy_run_timestamp_seconds %s\n' "$(date -u +%s)"
    if [[ "$current" == deployed ]]; then
      printf '# HELP cinetrack_auto_deploy_success_timestamp_seconds When auto-deploy last shipped a revision.\n'
      printf '# TYPE cinetrack_auto_deploy_success_timestamp_seconds gauge\n'
      printf 'cinetrack_auto_deploy_success_timestamp_seconds %s\n' "$(date -u +%s)"
    fi
  } > "$tmp"
  chmod 0644 "$tmp"
  if (( DRY_RUN == 1 )); then
    rm -f "$tmp"
  else
    mv -f "$tmp" "$METRICS_FILE"
  fi
  say "state=$current revision=${revision:0:8}"
}

# Keep the running Prometheus on the configuration of the revision in production.
#
# Prometheus used to mount prometheus.yml and the alert rules one file at a time
# from the working checkout. A file bind mount holds the inode it was given, and
# `git pull` replaces files rather than editing them, so the container kept
# reading the old copies. Eight auto-deploy alerts merged in August were never
# loaded, and nothing noticed for a month. Prometheus now mounts this directory,
# and this function is the one writer. It copies the files from the deployed
# commit, validates the rules with the same promtool Prometheus runs, swaps them
# in by rename, and asks Prometheus to reload. Every outcome is written as a
# metric, so a sync that stops working raises an alert rather than going quiet.
sync_monitoring() {
  local revision="$1" staged changed=0 ok=0 file
  (( DRY_RUN == 1 )) && return 0
  staged="$(mktemp -d)"
  if git -C "$REPO_DIR" archive "$revision" -- \
      "${MONITORING_FILES[@]/#/ops/prometheus/}" | tar -x -C "$staged" 2>/dev/null; then
    mkdir -p "$MONITORING_DIR"
    for file in "${MONITORING_FILES[@]}"; do
      cmp -s "$staged/ops/prometheus/$file" "$MONITORING_DIR/$file" || changed=1
    done
    local promtool_image="$PROMTOOL_IMAGE"
    if [[ -z "$promtool_image" ]]; then
      promtool_image="$(docker inspect --format '{{.Config.Image}}' \
        "$PROMETHEUS_CONTAINER" 2>/dev/null || true)"
    fi
    if (( changed == 0 )); then
      ok=1
    elif [[ -z "$promtool_image" ]]; then
      say "cannot tell which image $PROMETHEUS_CONTAINER runs; keeping the loaded rules"
    elif ! docker run --rm --volume "$staged/ops/prometheus:/config:ro" \
        --entrypoint promtool "$promtool_image" check rules /config/cinetrack-alerts.yml >/dev/null 2>&1; then
      say "monitoring rules at ${revision:0:8} fail promtool; keeping the loaded ones"
    else
      for file in "${MONITORING_FILES[@]}"; do
        cp "$staged/ops/prometheus/$file" "$MONITORING_DIR/.$file.new"
        chmod 0644 "$MONITORING_DIR/.$file.new"
        mv -f "$MONITORING_DIR/.$file.new" "$MONITORING_DIR/$file"
      done
      # A reload that Prometheus rejects keeps the previous configuration
      # running, so success is read back from Prometheus, not assumed.
      #
      # Read whole, then searched. `wget | grep -q` under pipefail failed
      # whenever grep found the line and exited while wget was still writing
      # the rest of the page: wget died of SIGPIPE, and an accepted reload was
      # reported as rejected.
      if docker kill --signal HUP "$PROMETHEUS_CONTAINER" >/dev/null 2>&1; then
        sleep "${AUTO_DEPLOY_RELOAD_WAIT:-3}"
        local prometheus_metrics
        prometheus_metrics="$(docker exec "$PROMETHEUS_CONTAINER" \
          wget -qO- http://localhost:9090/metrics 2>/dev/null || true)"
        if grep -q '^prometheus_config_last_reload_successful 1$' <<<"$prometheus_metrics"; then
          ok=1
          say "monitoring configuration synced to ${revision:0:8} and reloaded"
        else
          say "Prometheus did not accept the configuration from ${revision:0:8}"
        fi
      else
        say "could not signal $PROMETHEUS_CONTAINER to reload"
      fi
    fi
  else
    say "could not read the monitoring files at ${revision:0:8}"
  fi
  rm -rf "$staged"

  # Files written here reach Prometheus only if this is the directory it
  # mounts. A container still on the old file mounts reloads happily and keeps
  # the old rules, which is the exact failure this exists to end.
  local mounts
  mounts="$(docker inspect --format '{{range .Mounts}}{{.Source}}{{"\n"}}{{end}}' \
    "$PROMETHEUS_CONTAINER" 2>/dev/null || true)"
  if (( ok == 1 )) && ! grep -qxF "$MONITORING_DIR" <<<"$mounts"; then
    say "$PROMETHEUS_CONTAINER does not mount $MONITORING_DIR; recreate it from docker-compose.monitoring.yml"
    ok=0
  fi

  # Unchanged files are "in sync" only with a Prometheus that is running. A
  # stopped container still reports its mounts, so the check above passed for
  # the four and a half days after 2026-10-20 that this one was down.
  if (( ok == 1 )) && [[ "$(docker inspect --format '{{.State.Running}}' \
      "$PROMETHEUS_CONTAINER" 2>/dev/null || true)" != true ]]; then
    say "$PROMETHEUS_CONTAINER is not running; no rules are being evaluated"
    ok=0
  fi

  local tmp
  tmp="$(mktemp "${MONITORING_METRICS_FILE}.XXXXXX")"
  {
    printf '# HELP cinetrack_monitoring_sync_success Whether Prometheus runs the monitoring configuration of the deployed revision.\n'
    printf '# TYPE cinetrack_monitoring_sync_success gauge\n'
    printf 'cinetrack_monitoring_sync_success %s\n' "$ok"
    printf '# HELP cinetrack_monitoring_sync_timestamp_seconds When the monitoring sync last ran.\n'
    printf '# TYPE cinetrack_monitoring_sync_timestamp_seconds gauge\n'
    printf 'cinetrack_monitoring_sync_timestamp_seconds %s\n' "$(date -u +%s)"
  } > "$tmp"
  chmod 0644 "$tmp"
  mv -f "$tmp" "$MONITORING_METRICS_FILE"
}

# ── Scheduled jobs ──────────────────────────────────────────────────────
#
# Prepared before anything is replaced, activated only after the containers are
# healthy. A failed deploy therefore leaves cron on the revision it had.

jobs_revision() {
  sed -n 's/^revision=//p' "$JOBS_DIR/current/RELEASE" 2>/dev/null || true
}

hold_jobs() {
  local wait="$1"
  mkdir -p "$JOBS_DIR/releases"
  exec {activity_lock}<>"$JOBS_DIR/activity.lock"
  flock -x -w "$wait" "$activity_lock"
}
let_jobs_run() { exec {activity_lock}>&-; }

# Build the copy under another name and rename it into place, so a directory
# named after a revision is always complete.
prepare_jobs() {
  local revision="$1" release="$JOBS_DIR/releases/$1" staged job
  [[ -f "$release/RELEASE" ]] && return 0
  mkdir -p "$JOBS_DIR/releases"
  staged="$(mktemp -d "$JOBS_DIR/releases/.staged.XXXXXX")"
  if ! git -C "$REPO_DIR" archive "$revision" | tar -x -C "$staged"; then
    say "could not extract ${revision:0:8} for the scheduled jobs"
    rm -rf "$staged"
    return 1
  fi
  for job in run_job.sh "${SCHEDULED_JOBS[@]}"; do
    if [[ ! -x "$staged/scripts/$job" ]] || ! check_job "$staged/scripts/$job"; then
      say "scripts/$job at ${revision:0:8} cannot run on this host"
      rm -rf "$staged"
      return 1
    fi
  done
  printf 'revision=%s\nrepository=%s\nprepared_at=%s\n' \
    "$revision" "$REPO_DIR" "$(date -u +%FT%TZ)" > "$staged/RELEASE"
  chmod -R a-w "$staged"
  mv -T "$staged" "$release"
}

# It parses, and what it imports is installed. Nothing of the job itself runs.
check_job() {
  case "$1" in
    *.sh) bash -n "$1" ;;
    *.py) python3 - "$1" <<'PY'
import ast, importlib.util, sys
tree = ast.parse(open(sys.argv[1], encoding="utf-8").read())
names = set()
for node in ast.walk(tree):
    if isinstance(node, ast.Import):
        names.update(alias.name.split(".")[0] for alias in node.names)
    elif isinstance(node, ast.ImportFrom) and node.level == 0:
        names.add(node.module.split(".")[0])
missing = sorted(n for n in names if importlib.util.find_spec(n) is None)
if missing:
    sys.exit("missing Python modules: " + ", ".join(missing))
PY
      ;;
  esac
}

# Needs `hold_jobs`. One rename moves every job at once; the release before it
# stays, and anything older goes.
activate_jobs() {
  local revision="$1" previous release
  previous="$(readlink "$JOBS_DIR/current" 2>/dev/null || true)"
  if [[ "$previous" != "releases/$revision" ]]; then
    ln -sfn "releases/$revision" "$JOBS_DIR/.current.new"
    mv -T "$JOBS_DIR/.current.new" "$JOBS_DIR/current"
    say "scheduled jobs now run ${revision:0:8}"
  fi
  for release in "$JOBS_DIR"/releases/* "$JOBS_DIR"/releases/.staged.*; do
    [[ -d "$release" ]] || continue
    case "releases/${release##*/}" in "releases/$revision" | "$previous") continue ;; esac
    # Only after a switch: on a quiet run `previous` is the live release, and
    # the one kept for a rollback would look unused.
    [[ "$previous" == "releases/$revision" ]] && continue
    chmod -R u+w "$release"
    rm -rf "$release"
  done
}

report_jobs() {
  local running="$1" ok=0 tmp
  [[ -n "$running" && "$(jobs_revision)" == "$running" ]] && ok=1
  tmp="$(mktemp "${JOBS_METRICS_FILE}.XXXXXX")"
  {
    printf '# HELP cinetrack_jobs_release_success Whether the scheduled jobs run the revision of the backend container.\n'
    printf '# TYPE cinetrack_jobs_release_success gauge\n'
    printf 'cinetrack_jobs_release_success %s\n' "$ok"
    printf '# HELP cinetrack_jobs_release_info The revision the scheduled jobs run.\n'
    printf '# TYPE cinetrack_jobs_release_info gauge\n'
    printf 'cinetrack_jobs_release_info{revision="%s"} 1\n' "$(jobs_revision)"
  } > "$tmp"
  chmod 0644 "$tmp"
  mv -f "$tmp" "$JOBS_METRICS_FILE"
}

# Bring the jobs to the revision that is running, for the first run on a host
# and for a rollback made by hand. A busy job lock is left for the next run.
sync_jobs() {
  local revision="$1"
  (( DRY_RUN == 1 )) && return 0
  if [[ "$(jobs_revision)" != "$revision" ]]; then
    # A revision from before run_job.sh cannot be a jobs release. The jobs stay
    # where they are and the metric says so.
    if git -C "$REPO_DIR" cat-file -e "$revision:scripts/run_job.sh" 2>/dev/null \
      && prepare_jobs "$revision"; then
      if hold_jobs 0; then
        activate_jobs "$revision"
      else
        say "a scheduled job is running; its release changes on the next run"
      fi
      let_jobs_run
    fi
  fi
  report_jobs "$revision"
}

compose() {
  docker compose -p cinetrack -f "$BUILD_DIR/docker-compose.prod.yml" \
    --project-directory "$BUILD_DIR" --env-file "$ENV_FILE" "$@"
}

deployed_revision() {
  docker inspect "${1:-cinetrack-backend-1}" \
    --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' 2>/dev/null || true
}

# Keep the backend's log across the swap. `compose up -d` replaces the
# container, and Docker deletes a container's log with it, so everything the
# old one wrote went on every deploy — including failures it logged and carried
# on past. Badge recomputation failed on every recorded episode for seven weeks
# that way (August to October 2026). The newest LOG_ARCHIVE_KEEP logs are kept,
# readable by this user only. Archiving never stops a deploy.
archive_backend_log() {
  local revision file
  revision="$(deployed_revision)"
  [[ -n "$revision" ]] || return 0
  (umask 077 && mkdir -p "$LOG_ARCHIVE_DIR") || return 0
  file="$LOG_ARCHIVE_DIR/backend-$(date -u +%Y%m%dT%H%M%SZ)-${revision:0:8}.log.gz"
  if ! (umask 077 && docker logs --timestamps cinetrack-backend-1 2>&1 | gzip > "$file"); then
    rm -f "$file"
    say "could not archive the backend log; deploying anyway"
    return 0
  fi
  # The timestamp leads the name, so a reverse sort is newest first.
  find "$LOG_ARCHIVE_DIR" -maxdepth 1 -name 'backend-*.log.gz' -printf '%f\n' \
    | sort -r | tail -n +"$((LOG_ARCHIVE_KEEP + 1))" \
    | while read -r old; do rm -f "$LOG_ARCHIVE_DIR/$old"; done || true
}

probe() { curl --fail --silent --max-time 10 "$1" >/dev/null 2>&1; }

# Anonymous, and rate-limited to 60 requests an hour per address as a result.
# This runs every ten minutes and spends two, so the margin is wide — but if it
# is ever exhausted the call fails, and a failed call must never read as
# approval.
github_api() {
  curl --fail --silent --max-time 20 \
    --header "Accept: application/vnd.github+json" \
    "https://api.github.com/repos/$REPO_SLUG/$1"
}

# The page and the script it loads. A page can answer 200 while the bundle it
# names is missing or unreadable, and then nothing renders.
probe_frontend() {
  local page asset
  page="$(curl --fail --silent --max-time 10 "$LOCAL_FRONTEND_URL" 2>/dev/null)" || return 1
  asset="$(grep -oE '/assets/[A-Za-z0-9._-]+\.js' <<<"$page" | head -n 1)" || return 1
  probe "${LOCAL_FRONTEND_URL%/}$asset"
}

# Both containers, on their own published ports. This is the rollback trigger.
healthy() {
  local attempt=0
  while (( attempt < ${1:-$HEALTH_ATTEMPTS} )); do
    if probe "$LOCAL_BACKEND_URL" && probe_frontend; then
      return 0
    fi
    attempt=$((attempt + 1))
    sleep "$HEALTH_INTERVAL"
  done
  return 1
}

# The whole path a real user takes. Not a rollback trigger — only a report.
edge_healthy() {
  local attempt=0
  while (( attempt < 5 )); do
    probe "$PUBLIC_HEALTH_URL" && return 0
    attempt=$((attempt + 1))
    sleep "$HEALTH_INTERVAL"
  done
  return 1
}

cleanup_worktree() {
  if [[ -d "$BUILD_DIR" ]]; then
    git -C "$REPO_DIR" worktree remove --force "$BUILD_DIR" 2>/dev/null || rm -rf "$BUILD_DIR"
  fi
}

[[ -r "$ENV_FILE" ]] || { say "no readable $ENV_FILE; this is not the production host"; exit 0; }

if [[ -z "$REPO_SLUG" ]]; then
  origin_url="$(git -C "$REPO_DIR" remote get-url origin)"
  # Both forms the remote can take: git@github.com:owner/repo.git and
  # https://github.com/owner/repo.git
  REPO_SLUG="$(sed -E 's#^.*github\.com[:/]##; s#\.git$##' <<<"$origin_url")"
fi
[[ "$REPO_SLUG" == */* ]] || { say "cannot determine the GitHub repository from origin"; exit 1; }

# Tolerated, like the drift check does: a transient network failure should not
# abort before anything has been reported. `origin/main` then keeps its last
# known value, which is a commit that already passed the same gate, and the
# drift metric shows the gap.
git -C "$REPO_DIR" fetch --quiet origin main 2>/dev/null || say "fetch failed; using the last known $BRANCH"
target="$(git -C "$REPO_DIR" rev-parse "$BRANCH")"
current="$(deployed_revision)"

# Monitoring follows what is running, whatever this run goes on to decide about
# the next revision, so a deploy blocked on CI does not also freeze the alerts.
if [[ -n "$current" && "$current" != unknown ]] \
  && git -C "$REPO_DIR" cat-file -e "${current}^{commit}" 2>/dev/null; then
  sync_monitoring "$current"
fi

# A revision that already failed here is not tried again: the commit has not
# changed, so neither has the reason. A new commit clears this by itself; to
# retry the same one, delete the file.
read -r failed_revision failed_state < <(cat "$FAILED_FILE" 2>/dev/null || true) || true
if [[ -n "${failed_revision:-}" && "$failed_revision" == "$target" ]]; then
  if [[ "$target" == "$current" ]] && healthy 1; then
    say "${target:0:8} failed earlier and answers now"
    (( DRY_RUN == 1 )) || rm -f "$FAILED_FILE"
  else
    say "${target:0:8} already failed here ($failed_state); waiting for a new commit"
    report "$failed_state" "$target"
    exit 0
  fi
fi

if [[ -n "$current" && "$current" != unknown ]] \
  && git -C "$REPO_DIR" cat-file -e "${current}^{commit}" 2>/dev/null; then
  sync_jobs "$current"
fi

if [[ "$target" == "$current" ]]; then
  report idle "$target"
  exit 0
fi

# Ask GitHub what it thinks of this commit. Read-only, and the answer must be
# unambiguous in the affirmative — anything else waits.
if ! checks_json="$(github_api "commits/$target/check-runs?per_page=100")"; then
  say "cannot read CI results from GitHub for ${target:0:8} (rate limit or network)"
  report blocked_api "$target"
  exit 0
fi

# A partial answer is not an answer. If more check runs exist than came back,
# the missing ones could be the failing ones, and approving on the visible
# subset is exactly the mistake this whole gate exists to prevent.
total_checks="$(jq -r '.total_count // 0' <<<"$checks_json")"
returned_checks="$(jq -r '.check_runs | length' <<<"$checks_json")"
if [[ "$total_checks" != "$returned_checks" ]]; then
  say "GitHub returned $returned_checks of $total_checks check runs for ${target:0:8}; not deciding on a partial answer"
  report blocked_api "$target"
  exit 0
fi

# Dependabot's updater runs on the default branch's head, and its job shows up
# among that commit's check runs. It verifies nothing about the revision — it
# is Dependabot trying to open a pull request — yet when it cannot (a security
# fix with no compatible path, say) it fails, and that failure held a green
# release back for eight hours on 2026-10-25. Its runs are told apart by the
# workflow path GitHub gives them, not by the check name, which is free text.
if ! runs_json="$(github_api "actions/runs?head_sha=$target&per_page=100")"; then
  say "cannot read workflow runs from GitHub for ${target:0:8} (rate limit or network)"
  report blocked_api "$target"
  exit 0
fi
total_runs="$(jq -r '.total_count // 0' <<<"$runs_json")"
returned_runs="$(jq -r '.workflow_runs | length' <<<"$runs_json")"
if [[ "$total_runs" != "$returned_runs" ]]; then
  say "GitHub returned $returned_runs of $total_runs workflow runs for ${target:0:8}; not deciding on a partial answer"
  report blocked_api "$target"
  exit 0
fi
updater_suites="$(jq -c '[.workflow_runs[]
  | select(.event == "dynamic" and ((.path // "") | startswith("dynamic/dependabot/")))
  | .check_suite_id]' <<<"$runs_json")"

checks="$(jq -r --argjson skip "$updater_suites" '.check_runs[]
  | select(.check_suite.id as $suite | ($skip | index($suite)) == null)
  | [.name, .status, (.conclusion // "none")] | @tsv' <<<"$checks_json")"

if [[ -z "$checks" ]]; then
  # No check runs at all. Either CI has not started yet or this commit is not
  # covered by any workflow. Both mean "unverified", and unverified never ships.
  say "no CI results yet for ${target:0:8}"
  report waiting_ci "$target"
  exit 0
fi

# The verification a release may not ship without, by exact name.
#
# One name, because one job already means all of them: `CI Gate` is defined as
# "require every CI job to succeed", so naming it is the aggregate verdict
# rather than a list that has to be kept in step with the workflow.
#
# It has to be named at all because the gate below refused zero checks and a
# partial page and then accepted any non-empty remainder — "every verdict I saw
# was good", which is not "the verification I require happened". During a
# rename, or a window where only a fast scanner has registered, the set that
# arrives can be real, complete, green, and not include the tests.
#
# A rename now makes a deploy wait and say which name is missing. That is a
# five-second fix, against a release that shipped on the strength of a secret
# scan.
REQUIRED_CHECKS=("CI Gate")

# Drop the checks this revision cannot have affected, before judging the rest.
waived=()
if [[ -n "$current" && "$current" != unknown ]] \
  && git -C "$REPO_DIR" cat-file -e "${current}^{commit}" 2>/dev/null; then
  for check in "${WAIVABLE_CHECKS[@]}"; do
    declare -n check_paths="${check}_paths"
    if [[ -z "$(git -C "$REPO_DIR" rev-list "${current}..${target}" --max-count=1 \
      -- "${check_paths[@]}" 2>/dev/null)" ]]; then
      waived+=("$check")
    fi
    unset -n check_paths
  done
fi

if (( ${#waived[@]} > 0 )); then
  # Exact names, not a regex: a check name is free text and could contain
  # anything a pattern would treat as syntax.
  # The trailing `-` is load-bearing: given only a filename, awk reads that
  # file and never touches stdin, so the here-string would be silently
  # discarded and every check would vanish along with it.
  checks="$(awk -F'\t' 'NR==FNR { skip[$0]=1; next } !($1 in skip)' \
    <(printf '%s\n' "${waived[@]}") - <<<"$checks")"
  say "not waiting on ${waived[*]}: this revision touches none of their paths"
fi

# Everything was waived, which means nothing actually examined this revision.
# However unlikely that is, it must not read as approval.
if [[ -z "$checks" ]]; then
  say "every check for ${target:0:8} was waived; nothing verified it"
  report waiting_ci "$target"
  exit 0
fi

# Named evidence, not "whatever turned up".
#
# The gate refused zero checks and a partial page, then accepted any non-empty
# remainder. That is "every verdict I saw was good", which is not the same as
# "the verification I require happened". During a workflow rename, or a window
# where only a fast scanner has registered, the set that arrives can be real,
# complete, green — and not include the tests.
#
# So the checks that must exist are named. A rename is then a deploy that waits
# and says which name it is missing, which is a five-second fix, rather than a
# release that shipped on the strength of a secret scan.
for required in "${REQUIRED_CHECKS[@]}"; do
  verdict="$(awk -F'\t' -v want="$required" '$1 == want { print $2 "/" $3 }' <<<"$checks")"
  if [[ -z "$verdict" ]]; then
    say "no '$required' check for ${target:0:8}; the required verification has not run"
    report waiting_ci "$target"
    exit 0
  fi
  # `skipped` and `neutral` are accepted from ordinary jobs, which is right —
  # a job that had nothing to do did not fail. They are not accepted from this
  # one: a release verdict that was skipped verified nothing.
  if [[ "$verdict" == completed/skipped || "$verdict" == completed/neutral ]]; then
    say "'$required' for ${target:0:8} was $verdict; the release verdict must be a real pass"
    report blocked_ci "$target"
    exit 0
  fi
done

pending="$(awk -F'\t' '$2 != "completed"' <<<"$checks" || true)"
if [[ -n "$pending" ]]; then
  say "CI still running for ${target:0:8}: $(awk -F'\t' '{print $1}' <<<"$pending" | paste -sd' ')"
  report waiting_ci "$target"
  exit 0
fi

# `neutral` and `skipped` are passes: a job that correctly decided it had
# nothing to do is not a failure. Everything else — failure, cancelled,
# timed_out, action_required — blocks.
bad="$(awk -F'\t' '$3 != "success" && $3 != "neutral" && $3 != "skipped"' <<<"$checks" || true)"
if [[ -n "$bad" ]]; then
  say "CI not green for ${target:0:8}: $(awk -F'\t' '{print $1"="$3}' <<<"$bad" | paste -sd' ')"
  report blocked_ci "$target"
  exit 0
fi

# Check runs are not the only verdict GitHub carries. The older commit-status
# API is what third-party integrations post to, and a scanner reporting there
# would be invisible to the query above.
#
# The combined `state` cannot be used directly: with no statuses at all GitHub
# reports the combination as `pending`, which is indistinguishable from a real
# one still running. Requiring it green would have blocked every deploy
# permanently. So the individual statuses are read instead, and an empty list
# means nothing to satisfy.
if ! status_json="$(github_api "commits/$target/status?per_page=100")"; then
  say "cannot read commit statuses from GitHub for ${target:0:8}"
  report blocked_api "$target"
  exit 0
fi
statuses="$(jq -r '.statuses[] | [.context, .state] | @tsv' <<<"$status_json")"
if [[ -n "$statuses" ]]; then
  bad_status="$(awk -F'\t' '$2 != "success"' <<<"$statuses" || true)"
  if [[ -n "$bad_status" ]]; then
    say "commit status not green for ${target:0:8}: $(awk -F'\t' '{print $1"="$2}' <<<"$bad_status" | paste -sd' ')"
    report blocked_ci "$target"
    exit 0
  fi
fi

# The vhost ships by hand. Refuse the whole revision rather than deploy the
# images and leave the edge behaving as it did before — that failure is silent,
# which is exactly how the event-stream release went out half-applied.
if [[ -r "$VHOST_DEPLOYED" ]] \
  && ! git -C "$REPO_DIR" show "$target:nginx/vazute.com.conf" 2>/dev/null \
     | cmp -s - "$VHOST_DEPLOYED"; then
  say "${target:0:8} changes the nginx vhost; that needs root and a shared reload. deploy it by hand."
  report blocked_nginx "$target"
  exit 0
fi

# Does this revision add schema? Decide before anything is replaced, because it
# determines whether a rollback is available at all.
migrations_added=0
if [[ -n "$current" && "$current" != unknown ]] \
  && git -C "$REPO_DIR" cat-file -e "${current}^{commit}" 2>/dev/null; then
  migrations_added="$(git -C "$REPO_DIR" rev-list --count "${current}..${target}" \
    -- backend/migrations/ 2>/dev/null || echo 0)"
else
  # Unknown starting point: assume the worst and keep the rollback path closed.
  migrations_added=1
fi

if (( DRY_RUN == 1 )); then
  say "would deploy ${target:0:8} (production has ${current:0:8}); migrations=$migrations_added; rollback=$( (( migrations_added > 0 )) && echo unavailable || echo available)"
  exit 0
fi

say "deploying ${target:0:8} (production has ${current:0:8}); migrations=$migrations_added"

# From here on a command that fails ends the script. That used to end it without
# a word: the metric kept the state of the run before, and a build that broke
# looked like a quiet night.
# shellcheck disable=SC2317,SC2329  # called by the trap
finish() {
  local status=$?
  cleanup_worktree
  if (( REPORTED == 0 )); then
    say "stopped before ${target:0:8} was live (exit $status)"
    report failed "$target"
  fi
}
trap finish EXIT

prepare_jobs "$target"
cleanup_worktree
git -C "$REPO_DIR" worktree add --detach --quiet "$BUILD_DIR" "$target"

# Keep what is running, so there is something to return to. Taken from the
# containers, not from `:latest`: a run that built and then stopped leaves its
# own unproven image under that name, and the next run would have saved it as
# the one to go back to.
rollback_ready=1
for image in cinetrack-backend cinetrack-frontend; do
  running_image="$(docker inspect --format '{{.Image}}' "$image-1" 2>/dev/null || true)"
  if [[ -n "$running_image" ]] && docker image inspect "$running_image" >/dev/null 2>&1; then
    docker tag "$running_image" "$image:rollback"
  else
    rollback_ready=0
  fi
done

# The sequence from docs/release-process.md, in that order and complete.
compose up -d db
"$BUILD_DIR/scripts/provision_db_role.sh" "$ENV_FILE"
GIT_REVISION="$target" compose build backend frontend
compose run --rm --no-deps backend /usr/local/bin/cinetrack --check-config
compose run --rm --no-deps backend /usr/local/bin/cinetrack --check-smtp

# Hydration and the release sync run inside the container about to be replaced,
# and the import writes the tables a migration may change. None of them is
# interrupted: the build is cached, and the next run tries again.
if ! hold_jobs "$JOBS_WAIT"; then
  say "a scheduled job is still running after ${JOBS_WAIT}s; ${target:0:8} waits for the next run"
  report waiting_jobs "$target"
  exit 0
fi

compose --profile ops run --rm migrate
"$BUILD_DIR/scripts/provision_db_role.sh" "$ENV_FILE"
archive_backend_log
# Not left to `set -e`: a container that cannot start makes this fail, and that
# is the moment the rollback below exists for.
compose up -d || say "docker compose could not start ${target:0:8}"

if healthy && [[ "$(deployed_revision)" == "$target" \
    && "$(deployed_revision cinetrack-frontend-1)" == "$target" ]]; then
  rm -f "$FAILED_FILE"
  activate_jobs "$target"
  let_jobs_run
  report_jobs "$target"
  if edge_healthy; then
    say "healthy on ${target:0:8}"
    report deployed "$target"
    sync_monitoring "$target"
    exit 0
  fi
  # The release itself is good. Something between the containers and the
  # public name is not, and no image swap addresses that.
  say "containers are healthy on ${target:0:8} but $PUBLIC_HEALTH_URL is not answering; not rolling back"
  report edge_unhealthy "$target"
  exit 1
fi

say "containers unhealthy after deploying ${target:0:8}"

if (( migrations_added > 0 )); then
  say "this revision applied $migrations_added migration(s): the previous image would refuse to start against the new schema. leaving it up for a human."
  printf '%s stuck\n' "$target" > "$FAILED_FILE"
  report stuck "$target"
  exit 1
fi
if (( rollback_ready == 0 )); then
  say "no saved images to return to."
  printf '%s stuck\n' "$target" > "$FAILED_FILE"
  report stuck "$target"
  exit 1
fi

say "rolling back"
for image in cinetrack-backend cinetrack-frontend; do
  docker tag "$image:rollback" "$image:latest"
done
# The failed revision's log is the one most worth keeping.
archive_backend_log
compose up -d || say "docker compose could not start ${current:0:8} again"

if healthy; then
  say "rolled back to ${current:0:8} and healthy"
  printf '%s rolled_back\n' "$target" > "$FAILED_FILE"
  report rolled_back "$target"
else
  say "still unhealthy after rollback"
  printf '%s stuck\n' "$target" > "$FAILED_FILE"
  report stuck "$target"
fi
exit 1
