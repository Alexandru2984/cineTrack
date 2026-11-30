# Secret rotation runbook

All runtime secrets live in `.env.prod` (mode 600, gitignored). Editing that
file leaves a `.env.prod.bak*` copy behind; those are cleartext copies of the
**old** secrets, so prune them after rotating:

```bash
scripts/prune-env-backups.sh            # dry run
scripts/prune-env-backups.sh --apply    # keep newest 3, delete the rest
```

Never print a secret to a shared terminal, a commit, or a log. Generate with
`openssl rand` / `head -c … /dev/urandom` and pipe straight into the file.

## Auditing what is on disk

```bash
scripts/check_secret_hygiene.sh             # modes, tracking, ignore rules
scripts/check_secret_hygiene.sh --strict    # also fail on leftover PII exports
```

Run it after every rotation and after any task that drops a credential into the
work tree. It never prints file contents, so its output is safe to paste.

The check exists because gitignoring a secret is not the same as protecting it.
`r2_api_key.txt` was created at mode 0644 and stayed that way: gitleaks reads
history, `git status` reads the index, and neither inspects a file mode, so the
whole pipeline reported green while a live R2 access key was readable by every
process on a host that runs twenty-odd unrelated containers.

**A mode fix is not a rotation.** Tightening permissions stops future reads; it
does nothing about reads that already happened. Any credential found exposed is
compromised until rotated — and a rotation is not finished until the old
credential is seen to fail (see "Closed: the exposed R2 key" below).

## Per-secret impact and procedure

| Secret | Blast radius when rotated | How |
|--------|---------------------------|-----|
| `JWT_SECRET` | **Low.** Only signs 15-minute access tokens. Refresh tokens are random and stored SHA-256-hashed, so sessions survive — clients silently re-mint an access token on the next refresh. | `openssl rand -hex 48`, replace value, restart backend. |
| `TOTP_ENCRYPTION_KEY` | **HIGH — do not rotate casually.** AES-GCM key that encrypts stored TOTP secrets (user-bound AAD). Changing it makes every enrolled 2FA secret undecryptable, locking out 2FA users. | Only with a re-encryption migration: decrypt-with-old, re-encrypt-with-new for every row, in one transaction. Otherwise leave fixed. |
| `POSTGRES_PASSWORD` / app + migration role passwords | Medium. Connections drop until env + roles agree. | Rotate the role with `scripts/provision_db_role.sh`, update `APP_DATABASE_URL` / `MIGRATION_DATABASE_URL`, restart. |
| `R2_*` (runtime) and `BACKUP_R2_*` (backups) | Medium. Avatar/poster or backup writes fail until updated. Keep them **separate** keys (see `docs/backup-credentials.md`). | Create a new scoped token in Cloudflare R2, update env, verify with `scripts/backup_to_r2.sh`, then revoke the old token. |
| `SMTP_PASSWORD` | Low. Transactional mail pauses until updated. | Rotate at the mail provider, update env, `cinetrack --check-smtp`. |
| `TMDB_API_KEY` / `TMDB_READ_ACCESS_TOKEN` | Low. Catalogue lookups fail until updated. | Rotate in the TMDB dashboard, update env, restart. |
| `EXPO_PUSH_ACCESS_TOKEN` | Low. Release push notifications pause. | Rotate in Expo, update env, restart. |

## Backup encryption key (age)

`BACKUP_AGE_RECIPIENT` is public; the private key at
`/home/micu/vazute/backups/cinetrack-backup-age.key` (mode 600) is the **only**
way to read any backup and currently lives on the same host it protects. Keep a
copy off-host (a password-manager entry is enough) so a host loss does not take
the backups with it. See `docs/backup-credentials.md`.

## Closed: the exposed R2 key (2026-11-30)

`r2_api_key.txt` in the repository root held a live R2 access key at mode 0644
from 2026-08-12 until it was found and tightened to 0600. `.env.prod` moved to a
new runtime key on 2026-08-31, but the old token was never revoked: steps 5 and
6 of the procedure were skipped, and the file sat in the tree with a working
write-capable key until the 2026-11-30 audit validation tried it.

What closed it:

1. The old Cloudflare account token (named `vazute-backup`, the one whose id was
   the exposed access key) was set to **disabled** on 2026-11-30. A request
   signed with it is now refused; avatar uploads and poster fetches with the
   runtime key were re-verified afterwards.
2. `r2_api_key.txt` was deleted.
3. The token `.env.prod` used before 2026-08-31 (`Vazute R2`) turned out to be
   an account-wide R2 token with write access to every bucket, and it was
   also still active. It was disabled on 2026-11-30, and a request with it is
   now refused on both Văzute buckets.

The lesson is the one in the procedure's order: a new key in `.env.prod` is not
a rotation until the old one is revoked **and a request with it is seen to
fail**. Check the refusal, not the dashboard.

## After any rotation

1. `cinetrack --check-config` (and `--check-smtp` if mail changed) to validate.
2. Restart the affected service(s).
3. `scripts/prune-env-backups.sh --apply` to clear the old-secret copy.
4. `scripts/check_secret_hygiene.sh` to confirm nothing was left behind.
