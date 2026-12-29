#!/usr/bin/env bash
# Run one scheduled job from the release that is live.
#
#   run_job.sh sync_tmdb_catalog.py
#
# Cron used to call the scripts in the working checkout. `auto_deploy.sh` never
# touches that checkout, so the containers moved to a new revision and the nine
# scheduled scripts stayed on an old one (found on 2026-12-29). Every deploy now
# prepares an immutable copy of the repository under `jobs/releases/<revision>`
# and moves the `jobs/current` link to it. Cron calls this file through that
# link:
#
#   ~/.local/state/cinetrack/jobs/current/scripts/run_job.sh <script>
#
# A job that writes data, or runs inside the backend container, holds
# `activity.lock` shared until it ends. A deploy takes the same lock exclusively
# before it replaces anything. So a deploy waits for a running import, and a job
# that starts during a deploy waits and then runs the revision that won.
set -euo pipefail

JOBS_DIR="${CINETRACK_JOBS_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/cinetrack/jobs}"

say() { printf '[%s] %s\n' "$(date -u +%FT%TZ)" "$1" >&2; }

job="${1:?usage: run_job.sh <script> [arguments]}"
shift

case "$job" in
  sync_tmdb_catalog.py | hydrate_tmdb_catalog.sh | sync_release_schedules.sh | \
    indexnow_submit.py | backup_to_r2.sh | backup_restore_drill.sh)
    exec {activity_lock}<>"$JOBS_DIR/activity.lock"
    if ! flock -s -w "${CINETRACK_JOB_WAIT:-3600}" "$activity_lock"; then
      say "$job did not start: a deployment held the job lock for too long"
      exit 1
    fi
    ;;
  # These only observe, or are the deployment itself.
  auto_deploy.sh | check_deploy_drift.sh | monitoring_watchdog.sh) ;;
  *)
    say "$job is not a scheduled job"
    exit 2
    ;;
esac

# Resolved after the lock, and to the real directory: a link that moves later
# cannot change the files under this run.
release="$(readlink -f "$JOBS_DIR/current")"
if [[ ! -f "$release/RELEASE" || ! -x "$release/scripts/$job" ]]; then
  say "$job did not start: $JOBS_DIR/current is not a usable release"
  exit 1
fi
repository="$(sed -n 's/^repository=//p' "$release/RELEASE")"

# Secrets stay in the one file they were always in. The release holds none.
export ENV_FILE="${ENV_FILE:-$repository/.env.prod}"
export AUTO_DEPLOY_REPO_DIR="${AUTO_DEPLOY_REPO_DIR:-$repository}"
export DEPLOY_DRIFT_REPO_DIR="${DEPLOY_DRIFT_REPO_DIR:-$repository}"

exec "$release/scripts/$job" "$@"
