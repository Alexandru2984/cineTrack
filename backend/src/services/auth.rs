use chrono::{Duration, Utc};
use rand::TryRng;
use sqlx::{PgPool, Postgres, Transaction};
use std::time::Duration as StdDuration;
use tokio::time::Instant;
use uuid::Uuid;

use crate::config::Config;
use crate::dto::auth::*;
use crate::errors::AppError;
use crate::models::{
    EmailChangeToken, EmailVerificationToken, PasswordResetToken, RefreshToken, User,
};
use crate::services::email::EmailService;
use crate::services::revocation;
use crate::services::security_activity::{self, SecurityActivityKind};
use crate::utils::{jwt, password, totp, totp_secret};

const PASSWORD_RESET_RESPONSE_FLOOR: StdDuration = StdDuration::from_millis(250);
const PASSWORD_RESET_COOLDOWN_SECONDS: i64 = 10 * 60;
const EMAIL_VERIFICATION_TTL_HOURS: i64 = 24;
const EMAIL_VERIFICATION_COOLDOWN_SECONDS: i64 = 2 * 60;
const EMAIL_CHANGE_TTL_HOURS: i64 = 24;
// Longer than the verification cooldown: every request also mails the *old*
// address, and that inbox should not be usable as a way to pester someone.
const EMAIL_CHANGE_COOLDOWN_SECONDS: i64 = 5 * 60;
const LOGIN_FAILURE_LIMIT: i32 = 5;
const LOGIN_FAILURE_WINDOW_SECONDS: i64 = 15 * 60;
const LOGIN_LOCK_SECONDS: i64 = 15 * 60;
/// The longest a run of failures can lock an account for.
///
/// The lock doubles with each consecutive lock — 15 minutes, 30, an hour, and
/// so on — so expiry never hands out an unlimited series of fresh guessing
/// batches. It stops at a day: past that the cost falls entirely on the owner,
/// who can already recover by email, and a longer number protects nothing an
/// attacker could not simply wait out.
const LOGIN_LOCK_MAX_SECONDS: i64 = 24 * 60 * 60;

/// How long a just-rotated refresh token stays usable for a benign retry.
///
/// Strict rotation nukes every session on the account the instant an
/// already-consumed token is presented again. That is the right answer to a
/// stolen token replayed later, but it is the wrong answer to the common case
/// that produced most "I have to sign in again every time" reports: the client
/// rotated, the server committed, and the *response* was lost — a dropped mobile
/// connection, or two refreshes racing on launch — so the client still holds the
/// token it already sent and presents it once more. Within this window, on a
/// family that has not been revoked, that reuse is treated as the retry it almost
/// always is and a fresh pair is issued instead of destroying the account's
/// sessions. Outside it, or on a revoked family, reuse still trips the theft path
/// in full. The window is short on purpose: long enough to cover a lost response
/// and a launch race, short enough that a token genuinely stolen and replayed
/// later is still caught.
const REFRESH_REUSE_GRACE_SECONDS: i64 = 60;

/// Normalize an email for storage and lookup: trimmed and lowercased, so
/// `Test@X.com ` and `test@x.com` resolve to the same account.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Best-effort client metadata attached to a refresh token so users can review
/// their active sessions. Populated from request headers / peer address.
#[derive(Debug, Clone, Default)]
pub struct ClientInfo {
    pub user_agent: Option<String>,
    pub ip_address: Option<String>,
}

pub struct SecurityContext<'a> {
    pub email_service: &'a EmailService,
    pub client: &'a ClientInfo,
}

pub async fn register(
    pool: &PgPool,
    config: &Config,
    email_service: &EmailService,
    client: &ClientInfo,
    req: RegisterRequest,
) -> Result<(AuthResponse, String, bool), AppError> {
    let remember = req.remember_me.unwrap_or(true);
    if !req.accepted_terms {
        return Err(AppError::BadRequest(
            "You must accept the Terms of Use and Community Guidelines".to_string(),
        ));
    }
    if !req.confirmed_minimum_age {
        return Err(AppError::BadRequest(format!(
            "You must confirm that you are at least {} years old",
            crate::services::legal::MINIMUM_AGE_YEARS
        )));
    }

    let email = normalize_email(&req.email);
    // Perform the expensive work for duplicate and new accounts alike so the
    // generic conflict response does not expose account existence by timing.
    let password_hash = password::hash_password(&req.password).await?;

    let mut tx = pool.begin().await?;
    let user = sqlx::query_as::<_, User>(
        r#"INSERT INTO users (
            username,
            email,
            password_hash,
            is_public,
            terms_accepted_version,
            terms_accepted_at
        )
        VALUES ($1, $2, $3, FALSE, $4, NOW())
        ON CONFLICT DO NOTHING
        RETURNING *"#,
    )
    .bind(&req.username)
    .bind(&email)
    .bind(&password_hash)
    .bind(crate::services::legal::CURRENT_TERMS_VERSION)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        AppError::BadRequest(
            "Unable to create account. Please check your details and try again.".to_string(),
        )
    })?;

    sqlx::query(
        r#"INSERT INTO user_terms_acceptances (user_id, terms_version, accepted_at)
        SELECT id, $2, terms_accepted_at
        FROM users
        WHERE id = $1"#,
    )
    .bind(user.id)
    .bind(crate::services::legal::CURRENT_TERMS_VERSION)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    log::info!("audit: account registered user_id={}", user.id);

    // Best-effort: a verification email failure must not block account creation;
    // the user can request a fresh link later from the app.
    if let Err(error) =
        issue_email_verification(pool, config, email_service, user.id, &user.email).await
    {
        log::warn!(
            "failed to issue email verification at register user_id={}: {error}",
            user.id
        );
    }

    let (access_token, refresh_token) = issue_token_pair(
        pool,
        config,
        client,
        &user,
        SecurityActivityKind::AccountRegistered,
        remember,
    )
    .await?;

    let resp = AuthResponse {
        access_token,
        token_type: "Bearer".to_string(),
        expires_in: config.jwt_expiry_minutes * 60,
        user: UserResponse::from(user),
    };

    Ok((resp, refresh_token, remember))
}

pub async fn login(
    pool: &PgPool,
    config: &Config,
    email_service: &EmailService,
    client: &ClientInfo,
    req: LoginRequest,
) -> Result<(AuthResponse, String, bool), AppError> {
    // "Keep me logged in", defaulting to yes so a client that never sends the
    // field (and every existing one) keeps the persistent session it had before.
    let remember = req.remember_me.unwrap_or(true);
    let email = normalize_email(&req.email);
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(pool)
        .await?;

    // A locked account is refused before its password is examined, with the
    // same generic error every other rejection uses. Checking after the hash
    // comparison meant a locked account answered 401 for a wrong password and
    // 429 for the right one, so an attacker could recognise the moment they
    // guessed correctly and simply wait out the lock.
    if let Some(locked_candidate) = user
        .as_ref()
        .filter(|candidate| is_login_locked(candidate.login_locked_until))
    {
        // Counted, but the running lock is not moved: extending it let anyone
        // who knew the address hold the owner out indefinitely. Fresh batches
        // of guesses are held down by escalation instead — see
        // `record_login_failure`.
        record_login_failure(pool, locked_candidate.id).await?;
        crate::metrics::record_security_event(crate::metrics::SecurityEvent::LoginRejected);
        // The refusal still pays for one Argon2 run against the dummy hash, the
        // same work an address with no account does. A fixed sleep stood in for
        // it before, but a sleep is not the hash: in production it answered
        // about 75 ms slower than an unknown address, so a few wrong guesses
        // that tipped an address into the lock told an attacker it was
        // registered. The password is not compared against the real hash, so
        // the right one still cannot be recognised while locked.
        password::verify_password_or_dummy(&req.password, None).await?;
        return Err(AppError::Unauthorized(
            "Invalid email or password".to_string(),
        ));
    }

    let password_hash = user
        .as_ref()
        .and_then(|candidate| candidate.password_hash.as_deref());

    if !password::verify_password_or_dummy(&req.password, password_hash).await? {
        crate::metrics::record_security_event(crate::metrics::SecurityEvent::LoginRejected);
        if let Some(user) = &user {
            if record_login_failure(pool, user.id).await? {
                crate::metrics::record_security_event(crate::metrics::SecurityEvent::AccountLocked);
            }
        }
        return Err(AppError::Unauthorized(
            "Invalid email or password".to_string(),
        ));
    }
    let user =
        user.ok_or_else(|| AppError::Unauthorized("Invalid email or password".to_string()))?;

    // Second factor: only revealed after the password is confirmed, so it never
    // discloses whether an address has 2FA before credentials are correct.
    if user.totp_enabled {
        match req
            .totp_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            None => return Err(AppError::TwoFactorRequired),
            Some(code) => {
                if !verify_second_factor(pool, config, &user, code).await? {
                    crate::metrics::record_security_event(
                        crate::metrics::SecurityEvent::LoginRejected,
                    );
                    if record_login_failure(pool, user.id).await? {
                        crate::metrics::record_security_event(
                            crate::metrics::SecurityEvent::AccountLocked,
                        );
                    }
                    return Err(AppError::Unauthorized(
                        "Invalid two-factor code".to_string(),
                    ));
                }
            }
        }
    }

    clear_login_failures(pool, user.id).await?;

    sqlx::query(
        r#"DELETE FROM refresh_tokens
        WHERE refresh_tokens.user_id = $1
        AND (
            expires_at < NOW()
            OR (consumed_at IS NOT NULL AND consumed_at < NOW() - INTERVAL '7 days')
            OR (revoked_at IS NOT NULL AND revoked_at < NOW() - INTERVAL '7 days')
        )
        AND NOT EXISTS (
            SELECT 1 FROM refresh_tokens active
            WHERE active.family_id = refresh_tokens.family_id
              AND active.consumed_at IS NULL
              AND active.revoked_at IS NULL
              AND active.expires_at >= NOW()
        )"#,
    )
    .bind(user.id)
    .execute(pool)
    .await?;

    let (access_token, refresh_token) = issue_token_pair(
        pool,
        config,
        client,
        &user,
        SecurityActivityKind::LoginSucceeded,
        remember,
    )
    .await?;

    let email_service = email_service.clone();
    let recipient = user.email.clone();
    let user_agent = client.user_agent.clone();
    let ip_address = client.ip_address.clone();
    let pool = pool.clone();
    let user_id = user.id;
    actix_web::rt::spawn(async move {
        // Deciding this off the request path keeps a slow query from delaying
        // the sign-in, and a failure here must not suppress the alert: when the
        // check cannot run, send it.
        let worth_reporting =
            security_activity::is_sign_in_worth_reporting(&pool, user_id, user_agent.as_deref())
                .await
                .unwrap_or(true);
        if !worth_reporting {
            return;
        }
        email_service
            .send_new_login_alert(&recipient, user_agent.as_deref(), ip_address.as_deref())
            .await;
    });

    let resp = AuthResponse {
        access_token,
        token_type: "Bearer".to_string(),
        expires_in: config.jwt_expiry_minutes * 60,
        user: UserResponse::from(user),
    };

    Ok((resp, refresh_token, remember))
}

pub async fn refresh_token(
    pool: &PgPool,
    config: &Config,
    client: &ClientInfo,
    refresh_token: &str,
) -> Result<(AuthResponse, String, bool), AppError> {
    if !jwt::is_valid_refresh_token(refresh_token) {
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    }
    let token_hash = jwt::hash_refresh_token(refresh_token);
    let mut tx = pool.begin().await?;

    // Rotation holds the account row shared for its whole transaction, and every
    // path that revokes an account's sessions takes that row exclusively first
    // (`lock_account_for_revocation`). Without it, a revocation's
    // `UPDATE refresh_tokens ... WHERE user_id = $1` could not see the successor a
    // concurrent rotation was inserting, and the successor survived. A thief who
    // kept refreshing in a loop was mid-rotation most of the time: measured
    // locally, they kept a working session through a password change in 42 of
    // 60 attempts. The row is locked before the token, the same order the
    // revocations use, so the two cannot deadlock.
    let Some(owner_id) =
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM refresh_tokens WHERE token_hash = $1")
            .bind(&token_hash)
            .fetch_optional(&mut *tx)
            .await?
    else {
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    };
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(owner_id)
        .execute(&mut *tx)
        .await?;

    let stored = sqlx::query_as::<_, RefreshToken>(
        "SELECT * FROM refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::Unauthorized("Invalid refresh token".to_string()))?;

    // The row can look live and still belong to a session the owner ended.
    // Revocation updates every row of the family, but a rotation committing
    // alongside it inserts a successor that statement never saw, so the family
    // verdict is recorded separately. Read up front because it decides both
    // whether this token may be used at all and whether a reused token is a
    // benign retry or a genuine theft.
    let family_revoked = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM revoked_refresh_families
             WHERE user_id = $1 AND family_id = $2
         )",
    )
    .bind(stored.user_id)
    .bind(stored.family_id)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(consumed_at) = stored.consumed_at {
        let within_grace = Utc::now().signed_duration_since(consumed_at)
            <= Duration::seconds(REFRESH_REUSE_GRACE_SECONDS);
        if family_revoked || !within_grace {
            // Reuse of a token rotated longer ago than the grace window, or on a
            // family the owner has revoked, is the theft signal: nuke every
            // session for the account and flag it loudly for monitoring.
            log::warn!(
                "security: refresh token reuse detected, revoking all sessions user_id={}",
                stored.user_id
            );
            sqlx::query("DELETE FROM refresh_tokens WHERE user_id = $1")
                .bind(stored.user_id)
                .execute(&mut *tx)
                .await?;
            // Deleting the refresh rows stops the thief renewing, but the access
            // token they already hold is what they are using right now. Cut it off
            // in the same transaction, or the theft we just detected keeps working
            // for another fifteen minutes.
            cancel_pending_credential_actions(&mut tx, stored.user_id).await?;
            revocation::revoke_user(&mut tx, stored.user_id).await?;
            tx.commit().await?;
            crate::metrics::record_security_event(crate::metrics::SecurityEvent::RefreshTokenReuse);
            return Err(AppError::Unauthorized(
                "Refresh token reuse detected".to_string(),
            ));
        }
        // Reuse inside the grace window on a healthy family: almost always a lost
        // rotation response or two refreshes racing on launch. Re-issue a fresh
        // pair below rather than signing every device out. `consumed_at` is left
        // at its first value (see the COALESCE on the mark-consumed update), so
        // the window is measured from the original rotation and a token cannot be
        // kept alive indefinitely by replaying it every few seconds.
        log::info!(
            "refresh token reused within grace window, re-issuing user_id={} family_id={}",
            stored.user_id,
            stored.family_id
        );
    }

    if stored.revoked_at.is_some() {
        tx.commit().await?;
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    }

    if family_revoked {
        sqlx::query("UPDATE refresh_tokens SET revoked_at = NOW() WHERE id = $1")
            .bind(stored.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    }

    if stored.expires_at < Utc::now() {
        sqlx::query("DELETE FROM refresh_tokens WHERE id = $1")
            .bind(stored.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::Unauthorized("Refresh token expired".to_string()));
    }

    // COALESCE, not NOW(): a benign in-grace retry rotates again but must keep the
    // original consumption time, or replaying the token every few seconds would
    // slide the grace window forward forever and never expire.
    sqlx::query(
        "UPDATE refresh_tokens SET consumed_at = COALESCE(consumed_at, NOW()) WHERE id = $1",
    )
    .bind(stored.id)
    .execute(&mut *tx)
    .await?;

    // A grace-window retry leaves the family with more than one live token, and
    // the client keeps only one of them. Once a token is rotated normally, the
    // client has shown which one it kept, so the siblings are orphans; left
    // alone they would stay valid until expiry. Only siblings older than the
    // grace window are touched, so a token handed out in the same burst as this
    // one, and perhaps still on its way to the client, is not pulled from under
    // it.
    //
    // They are marked consumed, as of when they were issued, rather than
    // deleted. A client keeps one token, so nobody legitimate presents an orphan
    // again; whoever does is holding a second copy of the session. That is the
    // replay the grace window lets through: a thief presents a stolen token
    // moments before the owner's client does, both get a successor, and the
    // next rotation used to delete the other side's. A deleted row answers
    // "Invalid refresh token", so the owner was quietly signed out and the thief
    // kept the session. A consumed row outside the window is the theft path:
    // every session on the account ends, and it is logged and counted.
    if stored.consumed_at.is_none() {
        sqlx::query(
            "UPDATE refresh_tokens SET consumed_at = created_at
             WHERE family_id = $1 AND id <> $2
               AND consumed_at IS NULL AND revoked_at IS NULL
               AND created_at <= NOW() - ($3 * INTERVAL '1 second')",
        )
        .bind(stored.family_id)
        .bind(stored.id)
        .bind(REFRESH_REUSE_GRACE_SECONDS)
        .execute(&mut *tx)
        .await?;
    }

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(stored.user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Unauthorized("User not found".to_string()))?;

    // Rotation issues a new token pair for the *same* session, so the access
    // token keeps the family id. A fresh id per rotation would make a
    // revocation recorded moments earlier miss the token that replaced it.
    let access_token = jwt::generate_access_token(
        user.id,
        stored.family_id,
        &config.jwt_secret,
        config.jwt_expiry_minutes,
    )?;
    let new_refresh_token = jwt::generate_refresh_token();
    let new_token_hash = jwt::hash_refresh_token(&new_refresh_token);
    let expires_at = Utc::now() + Duration::days(config.jwt_refresh_expiry_days);

    sqlx::query(
        "INSERT INTO refresh_tokens
            (user_id, token_hash, expires_at, user_agent, ip_address, last_used_at, family_id, persistent)
         VALUES ($1, $2, $3, $4, $5, NOW(), $6, $7)",
    )
    .bind(user.id)
    .bind(&new_token_hash)
    .bind(expires_at)
    .bind(&client.user_agent)
    .bind(&client.ip_address)
    .bind(stored.family_id)
    // Carry the "keep me logged in" choice forward, so a session created without
    // it does not silently become persistent on its first rotation.
    .bind(stored.persistent)
    .execute(&mut *tx)
    .await?;

    cap_active_refresh_tokens(&mut tx, user.id).await?;
    tx.commit().await?;

    let resp = AuthResponse {
        access_token,
        token_type: "Bearer".to_string(),
        expires_in: config.jwt_expiry_minutes * 60,
        user: UserResponse::from(user),
    };

    // The rotated session keeps the "keep me logged in" choice it was created
    // with, so the web layer re-issues the same kind of cookie (persistent or
    // session-scoped) it had rather than resetting to the default.
    Ok((resp, new_refresh_token, stored.persistent))
}

pub async fn logout(pool: &PgPool, refresh_token: &str) -> Result<(), AppError> {
    if !jwt::is_valid_refresh_token(refresh_token) {
        return Ok(());
    }
    let token_hash = jwt::hash_refresh_token(refresh_token);
    let mut tx = pool.begin().await?;
    let Some(owner_id) =
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM refresh_tokens WHERE token_hash = $1")
            .bind(&token_hash)
            .fetch_optional(&mut *tx)
            .await?
    else {
        tx.commit().await?;
        return Ok(());
    };
    lock_account_for_revocation(&mut tx, owner_id).await?;
    let family_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT family_id FROM refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(family_id) = family_id {
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW()
             WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(family_id)
        .execute(&mut *tx)
        .await?;
        // Only this session: signing out on one device must leave the others
        // signed in.
        revocation::revoke_sessions(&mut tx, &[family_id]).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Change the password of an authenticated user after verifying the current
/// one, then revoke every refresh token so other sessions must re-authenticate.
pub async fn change_password(
    pool: &PgPool,
    config: &Config,
    security: &SecurityContext<'_>,
    user_id: Uuid,
    request: &crate::dto::auth::ChangePasswordRequest,
) -> Result<(), AppError> {
    let current_password = request.current_password.as_str();
    let new_password = request.new_password.as_str();
    let totp_code = request.totp_code.as_deref();
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    confirm_sensitive_action(pool, config, &user, current_password, totp_code).await?;

    let new_hash = password::hash_password(new_password).await?;

    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $2, updated_at = NOW() WHERE id = $1")
        .bind(user_id)
        .bind(&new_hash)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    // Changing a password after a compromise has to end the attacker's access
    // immediately. Revoking only the refresh tokens would leave whatever access
    // token they already hold working until it expired.
    //
    // Reset links were already cancelled here; that statement moved into the
    // helper, which also covers the pending email change this path used to
    // leave standing.
    cancel_pending_credential_actions(&mut tx, user_id).await?;
    revocation::revoke_user(&mut tx, user_id).await?;
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::PasswordChanged,
        security.client.user_agent.as_deref(),
        security.client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    let email_service = security.email_service.clone();
    let recipient = user.email;
    actix_web::rt::spawn(async move {
        email_service
            .send_password_changed_alert(&recipient, false)
            .await;
    });

    log::info!("audit: password changed user_id={user_id}");
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::CredentialChanged);

    Ok(())
}

/// Start a password reset. Always succeeds from the caller's perspective so the
/// response cannot be used to enumerate registered addresses. When the email
/// exists, a one-time token is stored (hashed) and a reset link is emailed.
pub async fn forgot_password(
    pool: &PgPool,
    config: &Config,
    email_service: &EmailService,
    email: &str,
) -> Result<(), AppError> {
    let respond_at = Instant::now() + PASSWORD_RESET_RESPONSE_FLOOR;
    let email = normalize_email(email);
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(pool)
        .await?;

    let Some(user) = user else {
        tokio::time::sleep_until(respond_at).await;
        return Ok(());
    };

    let token = jwt::generate_refresh_token();
    let token_hash = jwt::hash_refresh_token(&token);
    let expires_at = Utc::now() + Duration::hours(1);

    // The unique user index and conditional upsert make concurrent requests
    // atomic. A recent active token remains valid instead of generating more
    // email, while consumed or expired tokens can be replaced immediately.
    let issued = sqlx::query_as::<_, PasswordResetToken>(
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id) DO UPDATE
         SET token_hash = EXCLUDED.token_hash,
             expires_at = EXCLUDED.expires_at,
             consumed_at = NULL,
             created_at = NOW()
         WHERE password_reset_tokens.consumed_at IS NOT NULL
            OR password_reset_tokens.expires_at <= NOW()
            OR password_reset_tokens.created_at
               <= NOW() - ($4 * INTERVAL '1 second')
         RETURNING *",
    )
    .bind(user.id)
    .bind(&token_hash)
    .bind(expires_at)
    .bind(PASSWORD_RESET_COOLDOWN_SECONDS)
    .fetch_optional(pool)
    .await?;

    if issued.is_none() {
        tokio::time::sleep_until(respond_at).await;
        return Ok(());
    }

    let reset_url = format!(
        "{}/reset-password#token={}",
        config.frontend_url.trim_end_matches('/'),
        token
    );
    let email_service = email_service.clone();
    let recipient = user.email.clone();
    actix_web::rt::spawn(async move {
        email_service
            .send_password_reset(&recipient, &reset_url)
            .await;
    });

    log::info!("audit: password reset requested user_id={}", user.id);

    tokio::time::sleep_until(respond_at).await;
    Ok(())
}

/// Refuse a reset link that cannot succeed, before any of the expensive work.
///
/// The route checks the new password against the breach corpus, an outbound
/// request, and then hashes it. Both used to run for any string shaped like a
/// token, so a caller holding no link at all could make the server call out on
/// demand. This answers exactly what `reset_password` would for a link that is
/// unknown, spent or expired, and takes no lock: the reset itself re-checks
/// under `FOR UPDATE`, so a link consumed in between is still refused there.
pub async fn ensure_reset_token_usable(pool: &PgPool, token: &str) -> Result<(), AppError> {
    let refused = || AppError::BadRequest("Invalid or expired reset token".to_string());
    if !jwt::is_valid_refresh_token(token) {
        return Err(refused());
    }
    let usable = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM password_reset_tokens
             WHERE token_hash = $1 AND consumed_at IS NULL AND expires_at >= NOW()
         )",
    )
    .bind(jwt::hash_refresh_token(token))
    .fetch_one(pool)
    .await?;
    if usable {
        Ok(())
    } else {
        Err(refused())
    }
}

/// Complete a password reset using a one-time token. Consumes the token, sets
/// the new password and revokes all refresh tokens for the account.
pub async fn reset_password(
    pool: &PgPool,
    security: &SecurityContext<'_>,
    token: &str,
    new_password: &str,
) -> Result<(), AppError> {
    if !jwt::is_valid_refresh_token(token) {
        return Err(AppError::BadRequest(
            "Invalid or expired reset token".to_string(),
        ));
    }
    let token_hash = jwt::hash_refresh_token(token);
    let mut tx = pool.begin().await?;

    let stored = sqlx::query_as::<_, PasswordResetToken>(
        "SELECT * FROM password_reset_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest("Invalid or expired reset token".to_string()))?;

    if stored.consumed_at.is_some() || stored.expires_at < Utc::now() {
        return Err(AppError::BadRequest(
            "Invalid or expired reset token".to_string(),
        ));
    }

    let new_hash = password::hash_password(new_password).await?;
    let recipient = sqlx::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1")
        .bind(stored.user_id)
        .fetch_one(&mut *tx)
        .await?;

    sqlx::query("UPDATE password_reset_tokens SET consumed_at = NOW() WHERE id = $1")
        .bind(stored.id)
        .execute(&mut *tx)
        .await?;
    // Proving control of the inbox is the way back in for someone an attacker
    // has deliberately locked out. The level is reset with it, so the recovered
    // account does not start its next run at an hour-long lock inherited from
    // the attack it just survived.
    sqlx::query(
        "UPDATE users
         SET password_hash = $2,
             login_failed_attempts = 0,
             login_last_failed_at = NULL,
             login_lock_level = 0,
             login_locked_until = NULL,
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(stored.user_id)
    .bind(&new_hash)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(stored.user_id)
    .execute(&mut *tx)
    .await?;
    // A reset is the recovery path for an account someone else controls, so it
    // has to take the access tokens too, not just the refresh tokens.
    cancel_pending_credential_actions(&mut tx, stored.user_id).await?;
    revocation::revoke_user(&mut tx, stored.user_id).await?;
    security_activity::record_in_transaction(
        &mut tx,
        stored.user_id,
        SecurityActivityKind::PasswordReset,
        security.client.user_agent.as_deref(),
        security.client.ip_address.as_deref(),
    )
    .await?;

    tx.commit().await?;

    let email_service = security.email_service.clone();
    actix_web::rt::spawn(async move {
        email_service
            .send_password_changed_alert(&recipient, true)
            .await;
    });

    log::info!("audit: password reset completed user_id={}", stored.user_id);
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::CredentialChanged);

    Ok(())
}

/// Issue (or refresh) a one-time email-verification token and send the link.
/// Returns whether a new email was dispatched; a still-active token inside the
/// cooldown window is preserved and reported as `false` so callers can stay
/// uniform without generating repeat mail. Best-effort delivery (spawned).
pub async fn issue_email_verification(
    pool: &PgPool,
    config: &Config,
    email_service: &EmailService,
    user_id: Uuid,
    email: &str,
) -> Result<bool, AppError> {
    let token = jwt::generate_refresh_token();
    let token_hash = jwt::hash_refresh_token(&token);
    let expires_at = Utc::now() + Duration::hours(EMAIL_VERIFICATION_TTL_HOURS);

    let issued = sqlx::query_as::<_, EmailVerificationToken>(
        "INSERT INTO email_verification_tokens (user_id, token_hash, expires_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id) DO UPDATE
         SET token_hash = EXCLUDED.token_hash,
             expires_at = EXCLUDED.expires_at,
             consumed_at = NULL,
             created_at = NOW()
         WHERE email_verification_tokens.consumed_at IS NOT NULL
            OR email_verification_tokens.expires_at <= NOW()
            OR email_verification_tokens.created_at
               <= NOW() - ($4 * INTERVAL '1 second')
         RETURNING *",
    )
    .bind(user_id)
    .bind(&token_hash)
    .bind(expires_at)
    .bind(EMAIL_VERIFICATION_COOLDOWN_SECONDS)
    .fetch_optional(pool)
    .await?;

    if issued.is_none() {
        return Ok(false);
    }

    let verify_url = format!(
        "{}/verify-email#token={}",
        config.frontend_url.trim_end_matches('/'),
        token
    );
    let email_service = email_service.clone();
    let recipient = email.to_string();
    actix_web::rt::spawn(async move {
        email_service
            .send_email_verification(&recipient, &verify_url)
            .await;
    });

    Ok(true)
}

/// Confirm an email address from a one-time token. Consumes the token and marks
/// the account verified. Invalid, consumed, or expired tokens are rejected with
/// the same generic error.
pub async fn verify_email(pool: &PgPool, token: &str) -> Result<(), AppError> {
    if !jwt::is_valid_refresh_token(token) {
        return Err(AppError::BadRequest(
            "Invalid or expired verification token".to_string(),
        ));
    }
    let token_hash = jwt::hash_refresh_token(token);
    let mut tx = pool.begin().await?;

    let stored = sqlx::query_as::<_, EmailVerificationToken>(
        "SELECT * FROM email_verification_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest("Invalid or expired verification token".to_string()))?;

    if stored.consumed_at.is_some() || stored.expires_at < Utc::now() {
        return Err(AppError::BadRequest(
            "Invalid or expired verification token".to_string(),
        ));
    }

    sqlx::query("UPDATE email_verification_tokens SET consumed_at = NOW() WHERE id = $1")
        .bind(stored.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE users SET email_verified = TRUE, updated_at = NOW() WHERE id = $1")
        .bind(stored.user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    log::info!("audit: email verified user_id={}", stored.user_id);

    Ok(())
}

/// Start a change of the account's email address.
///
/// Nothing about the account moves here. The new address is parked in
/// `email_change_tokens` and only becomes the login once it proves it can
/// receive mail, so a typo costs the user a wait rather than their account.
///
/// The current password is required: a live session alone must not be enough to
/// redirect account recovery, or anyone reaching an unlocked device could point
/// the address at themselves and then use "forgot password" to take the rest.
pub async fn request_email_change(
    pool: &PgPool,
    config: &Config,
    security: &SecurityContext<'_>,
    user_id: Uuid,
    current_password: &str,
    new_email: &str,
    totp_code: Option<&str>,
) -> Result<(), AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    confirm_sensitive_action(pool, config, &user, current_password, totp_code).await?;

    let new_email = normalize_email(new_email);
    if new_email == user.email {
        return Err(AppError::BadRequest(
            "That is already your email address".to_string(),
        ));
    }

    let token = jwt::generate_refresh_token();
    let token_hash = jwt::hash_refresh_token(&token);
    let expires_at = Utc::now() + Duration::hours(EMAIL_CHANGE_TTL_HOURS);

    let mut tx = pool.begin().await?;
    let issued = sqlx::query_as::<_, EmailChangeToken>(
        "INSERT INTO email_change_tokens (user_id, new_email, token_hash, expires_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id) DO UPDATE
         SET new_email = EXCLUDED.new_email,
             token_hash = EXCLUDED.token_hash,
             expires_at = EXCLUDED.expires_at,
             consumed_at = NULL,
             created_at = NOW()
         WHERE email_change_tokens.created_at
               <= NOW() - ($5 * INTERVAL '1 second')
         RETURNING *",
    )
    .bind(user_id)
    .bind(&new_email)
    .bind(&token_hash)
    .bind(expires_at)
    .bind(EMAIL_CHANGE_COOLDOWN_SECONDS)
    .fetch_optional(&mut *tx)
    .await?;

    if issued.is_none() {
        return Err(AppError::TooManyRequests(
            "A change is already pending; check your inbox or try again shortly".to_string(),
        ));
    }

    // Whether another account holds the address is decided after the cooldown
    // and answered the same way as a free address: the request is recorded and
    // the old address told, only no link goes out, so the pending change can
    // never be confirmed. Sign-in and password reset hide which addresses are
    // registered; an earlier 409 here let any signed-in account test them one
    // by one, and before the cooldown at that. The unique constraint still
    // decides at confirmation, should somebody register a free address between
    // the request and the click.
    let taken = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM users WHERE email = $1 AND id <> $2)",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::EmailChangeRequested,
        security.client.user_agent.as_deref(),
        security.client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    let confirm_url = format!(
        "{}/confirm-email-change#token={}",
        config.frontend_url.trim_end_matches('/'),
        token
    );
    let email_service = security.email_service.clone();
    let old_address = user.email.clone();
    let new_address = new_email.clone();
    actix_web::rt::spawn(async move {
        if !taken {
            email_service
                .send_email_change_verification(&new_address, &confirm_url)
                .await;
        }
        // The old address is told regardless of whether the new one accepts
        // mail, because its owner is the person who needs to know first.
        email_service
            .send_email_change_notice(&old_address, &new_address)
            .await;
    });

    if taken {
        log::info!("audit: email change requested to an address in use user_id={user_id}");
    } else {
        log::info!("audit: email change requested user_id={user_id}");
    }

    Ok(())
}

/// Complete a change of address from the link mailed to the new one.
///
/// Confirming also marks the account verified: the address just demonstrated the
/// exact thing verification asks for.
pub async fn confirm_email_change(
    pool: &PgPool,
    client: &ClientInfo,
    token: &str,
) -> Result<(), AppError> {
    if !jwt::is_valid_refresh_token(token) {
        return Err(AppError::BadRequest(
            "Invalid or expired confirmation token".to_string(),
        ));
    }
    let token_hash = jwt::hash_refresh_token(token);
    let mut tx = pool.begin().await?;

    let stored = sqlx::query_as::<_, EmailChangeToken>(
        "SELECT * FROM email_change_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest("Invalid or expired confirmation token".to_string()))?;

    if stored.consumed_at.is_some() || stored.expires_at < Utc::now() {
        return Err(AppError::BadRequest(
            "Invalid or expired confirmation token".to_string(),
        ));
    }

    sqlx::query("UPDATE email_change_tokens SET consumed_at = NOW() WHERE id = $1")
        .bind(stored.id)
        .execute(&mut *tx)
        .await?;

    let updated = sqlx::query(
        "UPDATE users SET email = $2, email_verified = TRUE, updated_at = NOW() WHERE id = $1",
    )
    .bind(stored.user_id)
    .bind(&stored.new_email)
    .execute(&mut *tx)
    .await;

    match updated {
        Ok(_) => {}
        // Somebody registered this address while the link sat unopened. The
        // account keeps the address it has; nothing is lost but the request.
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            return Err(AppError::Conflict(
                "That email address was taken before you confirmed it".to_string(),
            ));
        }
        Err(error) => return Err(error.into()),
    }
    // Links already mailed to the address being replaced. A reset link is the
    // one that matters: it was a way into the account for whoever reads the old
    // inbox, which is often exactly the inbox being moved away from, and it
    // stayed good for its full hour after the move. A verification link is
    // harmless by now — confirming just marked the account verified — but it
    // was sent to an address the account no longer has, so it goes too.
    //
    // Not `cancel_pending_credential_actions`: that also switches off the
    // calendar feed and push registrations, which is right for recovering an
    // account and wrong for moving an address.
    sqlx::query(
        "UPDATE password_reset_tokens SET consumed_at = NOW()
         WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(stored.user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE email_verification_tokens SET consumed_at = NOW()
         WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(stored.user_id)
    .execute(&mut *tx)
    .await?;
    security_activity::record_in_transaction(
        &mut tx,
        stored.user_id,
        SecurityActivityKind::EmailChanged,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;

    tx.commit().await?;

    log::info!("audit: email changed user_id={}", stored.user_id);
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::CredentialChanged);

    Ok(())
}

/// Re-send a verification link for the authenticated user. Already-verified
/// accounts are a no-op so the response cannot be used to probe account state.
pub async fn resend_email_verification(
    pool: &PgPool,
    config: &Config,
    email_service: &EmailService,
    user_id: Uuid,
) -> Result<(), AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if user.email_verified {
        return Ok(());
    }

    issue_email_verification(pool, config, email_service, user.id, &user.email).await?;
    Ok(())
}

/// Gate actions that expose an account or its data to other users. Unverified
/// accounts can still use private tracking and finish account recovery.
pub async fn require_verified_email(pool: &PgPool, user_id: Uuid) -> Result<(), AppError> {
    let verified = sqlx::query_scalar::<_, bool>("SELECT email_verified FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if !verified {
        return Err(AppError::Forbidden(
            "Confirm your email before using this feature".to_string(),
        ));
    }
    Ok(())
}

const TOTP_ISSUER: &str = "Văzute";
const RECOVERY_CODE_COUNT: usize = 10;

/// Whether a stored lock timestamp is still in force.
fn is_login_locked(locked_until: Option<chrono::DateTime<Utc>>) -> bool {
    locked_until.is_some_and(|until| until > Utc::now())
}

async fn record_login_failure(pool: &PgPool, user_id: Uuid) -> Result<bool, AppError> {
    let locked = sqlx::query_scalar::<_, bool>(
        // An attempt against an account that is already locked changes nothing.
        //
        // It used to move the unlock time forward, which held an attacker at a
        // fresh batch of guesses — the property worth keeping — but also let
        // anyone who knew the address keep the owner out for as long as they
        // cared to, at one wrong password every quarter of an hour. The owner's
        // password was never wrong and email recovery was the only way back.
        //
        // The batches are held down by escalation instead: each consecutive
        // lock lasts twice as long as the last, to a ceiling. An attacker gets
        // fewer guesses per unit of time the longer they try, and nobody can
        // extend a lock that is already running.
        "WITH current AS (
            SELECT id,
                login_locked_until IS NOT NULL AND login_locked_until > NOW() AS locked,
                CASE
                    WHEN login_last_failed_at IS NULL
                      OR login_last_failed_at < NOW() - ($2 * INTERVAL '1 second')
                    THEN 1
                    ELSE LEAST(login_failed_attempts + 1, $3)
                END AS attempts,
                login_lock_level AS level
            FROM users
            WHERE id = $1
            FOR UPDATE
        ),
        next_state AS (
            SELECT id,
                locked,
                attempts,
                -- Doubling, capped, and computed from how many times this run
                -- has already been locked.
                LEAST($4 * POWER(2, LEAST(level, 20))::bigint, $5) AS lock_seconds,
                LEAST(level + 1, 20) AS next_level
            FROM current
        )
        UPDATE users AS target
        SET login_failed_attempts = CASE
                WHEN next_state.locked THEN target.login_failed_attempts
                ELSE next_state.attempts
            END,
            login_last_failed_at = CASE
                WHEN next_state.locked THEN target.login_last_failed_at
                ELSE NOW()
            END,
            login_locked_until = CASE
                WHEN next_state.locked THEN target.login_locked_until
                WHEN next_state.attempts >= $3
                THEN NOW() + (next_state.lock_seconds * INTERVAL '1 second')
                ELSE NULL
            END,
            login_lock_level = CASE
                WHEN next_state.locked THEN target.login_lock_level
                WHEN next_state.attempts >= $3 THEN next_state.next_level
                ELSE target.login_lock_level
            END
        FROM next_state
        WHERE target.id = next_state.id
        RETURNING target.login_locked_until IS NOT NULL
              AND target.login_locked_until > NOW()",
    )
    .bind(user_id)
    .bind(LOGIN_FAILURE_WINDOW_SECONDS)
    .bind(LOGIN_FAILURE_LIMIT)
    .bind(LOGIN_LOCK_SECONDS)
    .bind(LOGIN_LOCK_MAX_SECONDS)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);
    if locked {
        log::warn!("security: account locked after repeated sign-in failures user_id={user_id}");
    }
    Ok(locked)
}

async fn clear_login_failures(pool: &PgPool, user_id: Uuid) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE users
         SET login_failed_attempts = 0,
             login_last_failed_at = NULL,
             login_locked_until = NULL,
             -- The run is over, so the next one starts at the shortest lock.
             login_lock_level = 0
         WHERE id = $1
           AND (login_failed_attempts <> 0
             OR login_last_failed_at IS NOT NULL
             OR login_locked_until IS NOT NULL
             OR login_lock_level <> 0)",
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

fn decode_stored_totp_secret(
    config: &Config,
    user: &User,
) -> Result<(Vec<u8>, Option<String>), AppError> {
    let stored = user.totp_secret.as_deref().ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!("2FA enabled without a stored secret"))
    })?;
    let (secret, migrated) = if totp_secret::is_encrypted(stored) {
        (
            totp_secret::decrypt(&config.totp_encryption_key, user.id, stored)?,
            None,
        )
    } else {
        let secret = hex::decode(stored).map_err(|_| {
            AppError::InternalError(anyhow::anyhow!("legacy TOTP secret is not valid hex"))
        })?;
        let encrypted = totp_secret::encrypt(&config.totp_encryption_key, user.id, &secret)?;
        (secret, Some(encrypted))
    };
    if secret.len() != 20 {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "stored TOTP secret has the wrong length"
        )));
    }
    Ok((secret, migrated))
}

/// Verify a submitted second factor: a 6-digit TOTP code, or otherwise a
/// single-use recovery code (consumed atomically on success).
async fn verify_second_factor(
    pool: &PgPool,
    config: &Config,
    user: &User,
    code: &str,
) -> Result<bool, AppError> {
    let (secret, migrated_secret) = decode_stored_totp_secret(config, user)?;

    let is_totp_shape = code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit());
    if is_totp_shape {
        let now = Utc::now().timestamp().max(0) as u64;
        let Some(step) = totp::matching_step(&secret, code, now) else {
            return Ok(false);
        };
        let step = i64::try_from(step).map_err(|_| {
            AppError::InternalError(anyhow::anyhow!("TOTP counter does not fit the database"))
        })?;
        let accepted = sqlx::query(
            "UPDATE users
             SET totp_last_used_step = $2,
                 totp_secret = COALESCE($3, totp_secret),
                 updated_at = NOW()
             WHERE id = $1
               AND (totp_last_used_step IS NULL OR totp_last_used_step < $2)",
        )
        .bind(user.id)
        .bind(step)
        .bind(migrated_secret)
        .execute(pool)
        .await?
        .rows_affected();
        return Ok(accepted == 1);
    }

    // Recovery code: mark the matching unconsumed row consumed in one statement.
    let code_hash = jwt::hash_refresh_token(&normalize_recovery_code(code));
    let mut tx = pool.begin().await?;
    let consumed = sqlx::query(
        "UPDATE two_factor_recovery_codes SET consumed_at = NOW()
         WHERE user_id = $1 AND code_hash = $2 AND consumed_at IS NULL",
    )
    .bind(user.id)
    .bind(&code_hash)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if consumed == 1 {
        if let Some(encrypted) = migrated_secret {
            sqlx::query("UPDATE users SET totp_secret = $2, updated_at = NOW() WHERE id = $1")
                .bind(user.id)
                .bind(encrypted)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        log::warn!(
            "security: two-factor recovery code used user_id={}",
            user.id
        );
        crate::metrics::record_security_event(crate::metrics::SecurityEvent::RecoveryCodeUsed);
    }
    Ok(consumed == 1)
}

/// Re-authenticate a sensitive account action. Password-only accounts keep the
/// existing confirmation flow; accounts that opted into 2FA must also prove
/// possession of a current TOTP code or consume a recovery code.
pub async fn confirm_sensitive_action(
    pool: &PgPool,
    config: &Config,
    user: &User,
    password_input: &str,
    second_factor: Option<&str>,
) -> Result<(), AppError> {
    reconfirm_password(pool, user, password_input).await?;

    if user.totp_enabled {
        let code = second_factor
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .ok_or(AppError::TwoFactorRequired)?;
        if !verify_second_factor(pool, config, user, code).await? {
            record_login_failure(pool, user.id).await?;
            return Err(AppError::Unauthorized(
                "Invalid two-factor code".to_string(),
            ));
        }
    }

    Ok(())
}

/// Check the account password for a signed-in user, under the sign-in lock.
///
/// These confirmations used to sit outside the lock entirely. Sign-in locks an
/// account after a handful of wrong passwords or codes, but a session could be
/// used to guess both without limit through the actions that ask for them again:
/// changing the email or password, turning off two-factor, deleting the account.
/// With a stolen session and a phished password, the second factor was the only
/// thing left, and it could be walked through the email-change endpoint until a
/// code matched. The confirmations now spend the same attempts as sign-in, and a
/// locked account refuses them the same way.
async fn reconfirm_password(
    pool: &PgPool,
    user: &User,
    password_input: &str,
) -> Result<(), AppError> {
    if is_login_locked(user.login_locked_until) {
        return Err(AppError::TooManyRequests(
            "Too many incorrect attempts. Try again later.".to_string(),
        ));
    }
    let password_hash = user
        .password_hash
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("Password login is not enabled".to_string()))?;
    if !password::verify_password(password_input, password_hash).await? {
        record_login_failure(pool, user.id).await?;
        return Err(AppError::Unauthorized(
            "Current password is incorrect".to_string(),
        ));
    }
    Ok(())
}

/// Begin TOTP enrollment: store a fresh pending secret and return the base32
/// secret plus the otpauth URI for the authenticator app. Re-running before
/// activation simply rotates the pending secret.
pub async fn setup_two_factor(
    pool: &PgPool,
    config: &Config,
    user_id: Uuid,
    password_input: &str,
) -> Result<TwoFactorSetupResponse, AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if !user.email_verified {
        return Err(AppError::Forbidden(
            "Confirm your email before enabling two-factor authentication".to_string(),
        ));
    }

    // Re-confirm the password so a stolen access token alone cannot enroll a
    // second factor and lock the real owner out.
    reconfirm_password(pool, &user, password_input).await?;

    if user.totp_enabled {
        return Err(AppError::Conflict(
            "Two-factor authentication is already enabled".to_string(),
        ));
    }

    let secret = totp::generate_secret();
    let encrypted = totp_secret::encrypt(&config.totp_encryption_key, user_id, &secret)?;
    let updated = sqlx::query(
        "UPDATE users
         SET totp_secret = $2, totp_last_used_step = NULL, updated_at = NOW()
         WHERE id = $1
           AND totp_enabled = FALSE
           AND totp_secret IS NOT DISTINCT FROM $3",
    )
    .bind(user_id)
    .bind(encrypted)
    .bind(&user.totp_secret)
    .execute(pool)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err(AppError::Conflict(
            "Two-factor setup changed. Start setup again.".to_string(),
        ));
    }

    Ok(TwoFactorSetupResponse {
        secret: totp::base32_encode(&secret),
        otpauth_uri: totp::otpauth_uri(TOTP_ISSUER, &user.email, &secret),
    })
}

/// Activate TOTP once the user proves possession with a valid code. Generates a
/// fresh set of one-time recovery codes (returned in plaintext exactly here).
pub async fn enable_two_factor(
    pool: &PgPool,
    config: &Config,
    security: &SecurityContext<'_>,
    user_id: Uuid,
    code: &str,
) -> Result<Vec<String>, AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if !user.email_verified {
        return Err(AppError::Forbidden(
            "Confirm your email before enabling two-factor authentication".to_string(),
        ));
    }

    if user.totp_enabled {
        return Err(AppError::Conflict(
            "Two-factor authentication is already enabled".to_string(),
        ));
    }
    let stored_secret = user.totp_secret.clone().ok_or_else(|| {
        AppError::BadRequest("Start two-factor setup before confirming a code".to_string())
    })?;
    let (secret, _) = decode_stored_totp_secret(config, &user)?;
    let now = Utc::now().timestamp().max(0) as u64;
    let Some(step) = totp::matching_step(&secret, code, now) else {
        return Err(AppError::BadRequest(
            "That code is incorrect. Check your authenticator and try again.".to_string(),
        ));
    };
    let step = i64::try_from(step).map_err(|_| {
        AppError::InternalError(anyhow::anyhow!("TOTP counter does not fit the database"))
    })?;
    let encrypted = totp_secret::encrypt(&config.totp_encryption_key, user_id, &secret)?;

    let codes: Vec<String> = (0..RECOVERY_CODE_COUNT)
        .map(|_| generate_recovery_code())
        .collect();

    let mut tx = pool.begin().await?;
    let enabled = sqlx::query(
        "UPDATE users
         SET totp_enabled = TRUE,
             totp_secret = $2,
             totp_last_used_step = $3,
             updated_at = NOW()
         WHERE id = $1
           AND totp_enabled = FALSE
           AND totp_secret = $4
           AND (totp_last_used_step IS NULL OR totp_last_used_step < $3)",
    )
    .bind(user_id)
    .bind(encrypted)
    .bind(step)
    .bind(stored_secret)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if enabled != 1 {
        return Err(AppError::Conflict(
            "Two-factor setup changed. Start setup again.".to_string(),
        ));
    }
    sqlx::query("DELETE FROM two_factor_recovery_codes WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    for code in &codes {
        sqlx::query("INSERT INTO two_factor_recovery_codes (user_id, code_hash) VALUES ($1, $2)")
            .bind(user_id)
            .bind(jwt::hash_refresh_token(code))
            .execute(&mut *tx)
            .await?;
    }
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::TwoFactorEnabled,
        security.client.user_agent.as_deref(),
        security.client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    let email_service = security.email_service.clone();
    let recipient = user.email;
    actix_web::rt::spawn(async move {
        email_service
            .send_two_factor_changed_alert(&recipient, true)
            .await;
    });

    log::info!("audit: two-factor enabled user_id={user_id}");
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::CredentialChanged);

    Ok(codes)
}

/// Turn off TOTP after re-confirming the account password, clearing the secret
/// and all recovery codes.
pub async fn disable_two_factor(
    pool: &PgPool,
    config: &Config,
    security: &SecurityContext<'_>,
    user_id: Uuid,
    password_input: &str,
    totp_code: Option<&str>,
) -> Result<(), AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    confirm_sensitive_action(pool, config, &user, password_input, totp_code).await?;

    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE users
         SET totp_enabled = FALSE,
             totp_secret = NULL,
             totp_last_used_step = NULL,
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM two_factor_recovery_codes WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::TwoFactorDisabled,
        security.client.user_agent.as_deref(),
        security.client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    let email_service = security.email_service.clone();
    let recipient = user.email;
    actix_web::rt::spawn(async move {
        email_service
            .send_two_factor_changed_alert(&recipient, false)
            .await;
    });

    log::info!("audit: two-factor disabled user_id={user_id}");
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::CredentialChanged);

    Ok(())
}

/// A grouped, human-legible recovery code: 80 bits from the OS generator, as
/// sixteen lowercase base32 characters in `xxxx-xxxx-xxxx-xxxx`.
///
/// Codes are stored as unsalted SHA-256, which is fine only while guessing is
/// out of reach. Online, the second-factor lock stops it. Offline, after a
/// database leak, every stored hash is attacked at once, so the code itself
/// has to carry the margin: they were 64 bits of hex, and 80 bits keeps a
/// leaked table out of reach without a key the server would have to keep
/// forever. Base32 fits the extra bits into the same sixteen characters, and
/// its alphabet has no `0`, `1`, `8` or `9` to confuse with letters. The
/// global unique index on the hash stays collision-free across accounts.
fn generate_recovery_code() -> String {
    let mut bytes = [0u8; 10];
    rand::rngs::SysRng
        .try_fill_bytes(&mut bytes)
        .expect("OS RNG unavailable while generating a recovery code");
    group_recovery_code(&crate::utils::totp::base32_encode(&bytes).to_ascii_lowercase())
}

fn group_recovery_code(chars: &str) -> String {
    format!(
        "{}-{}-{}-{}",
        &chars[0..4],
        &chars[4..8],
        &chars[8..12],
        &chars[12..16]
    )
}

/// The form a recovery code was hashed in, from however it was typed: case
/// and spacing do not matter, and the dashes are optional. Codes issued
/// before the move to base32 were lowercase hex in the same grouping, so they
/// normalize to exactly what was stored for them and keep working.
fn normalize_recovery_code(input: &str) -> String {
    let chars: String = input
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if chars.len() == 16 && chars.is_ascii() {
        group_recovery_code(&chars)
    } else {
        input.trim().to_string()
    }
}

pub async fn get_current_user(pool: &PgPool, user_id: Uuid) -> Result<UserResponse, AppError> {
    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    Ok(UserResponse::from(user))
}

/// Issue a new access + refresh token pair, storing the refresh token in DB.
/// Caps active refresh tokens at 5 per user — oldest are deleted when exceeded.
async fn issue_token_pair(
    pool: &PgPool,
    config: &Config,
    client: &ClientInfo,
    user: &User,
    activity_kind: SecurityActivityKind,
    remember: bool,
) -> Result<(String, String), AppError> {
    let refresh_token = jwt::generate_refresh_token();
    let token_hash = jwt::hash_refresh_token(&refresh_token);
    let expires_at = Utc::now() + Duration::days(config.jwt_refresh_expiry_days);

    let mut tx = pool.begin().await?;

    // Hold the account row shared for the rest of this transaction, and confirm
    // the password the caller verified is still the account's password.
    //
    // The caller read the account once, before verifying, without a lock. A
    // password change or reset that committed in between revoked with
    // `UPDATE refresh_tokens ... WHERE user_id = $1` and cut access tokens off
    // at "now": the session inserted here was outside that statement's snapshot
    // and its access token was minted after the cutoff, so it survived the
    // change meant to end it (VAZ-01, 2026-11-15 audit). Both of those paths
    // update the account row first, so taking it `FOR SHARE` serializes them
    // with this insert exactly as rotation already does: either the change
    // waits and then revokes this session too, or this waits, reads the new
    // hash, and refuses with the same answer as a wrong password.
    let current_hash = sqlx::query_scalar::<_, Option<String>>(
        "SELECT password_hash FROM users WHERE id = $1 FOR SHARE",
    )
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::Unauthorized("Invalid email or password".to_string()))?;
    if current_hash != user.password_hash {
        crate::metrics::record_security_event(crate::metrics::SecurityEvent::LoginRejected);
        return Err(AppError::Unauthorized(
            "Invalid email or password".to_string(),
        ));
    }

    // The row is inserted before the access token is minted, because the access
    // token has to carry this session's identity and the database assigns it.
    let family_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO refresh_tokens (user_id, token_hash, expires_at, user_agent, ip_address, last_used_at, persistent)
         VALUES ($1, $2, $3, $4, $5, NOW(), $6)
         RETURNING family_id",
    )
    .bind(user.id)
    .bind(&token_hash)
    .bind(expires_at)
    .bind(&client.user_agent)
    .bind(&client.ip_address)
    .bind(remember)
    .fetch_one(&mut *tx)
    .await?;

    let access_token = jwt::generate_access_token(
        user.id,
        family_id,
        &config.jwt_secret,
        config.jwt_expiry_minutes,
    )?;

    cap_active_refresh_tokens(&mut tx, user.id).await?;
    security_activity::record_in_transaction(
        &mut tx,
        user.id,
        activity_kind,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    Ok((access_token, refresh_token))
}

/// List a user's active sessions (unconsumed, unrevoked, unexpired refresh
/// tokens). The session matching `current_refresh_token` is flagged.
pub async fn list_sessions(
    pool: &PgPool,
    user_id: Uuid,
    current_refresh_token: Option<&str>,
) -> Result<Vec<SessionResponse>, AppError> {
    let current_hash = current_refresh_token.map(jwt::hash_refresh_token);

    let tokens = sqlx::query_as::<_, RefreshToken>(
        r#"SELECT * FROM refresh_tokens
        WHERE user_id = $1
          AND consumed_at IS NULL
          AND revoked_at IS NULL
          AND expires_at > NOW()
        ORDER BY last_used_at DESC NULLS LAST, created_at DESC"#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok(tokens
        .into_iter()
        .map(|t| SessionResponse {
            current: current_hash.as_deref() == Some(t.token_hash.as_str()),
            id: t.id,
            user_agent: t.user_agent,
            ip_address: t.ip_address,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
        })
        .collect())
}

/// Resolve a mobile session from its active refresh token, then return all
/// active sessions while marking that exact token as current.
pub async fn list_sessions_for_refresh_token(
    pool: &PgPool,
    refresh_token: &str,
) -> Result<Vec<SessionResponse>, AppError> {
    if !jwt::is_valid_refresh_token(refresh_token) {
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    }

    let token_hash = jwt::hash_refresh_token(refresh_token);
    let user_id = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT user_id FROM refresh_tokens
        WHERE token_hash = $1
          AND consumed_at IS NULL
          AND revoked_at IS NULL
          AND expires_at > NOW()"#,
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::Unauthorized("Invalid refresh token".to_string()))?;

    let sessions = list_sessions(pool, user_id, Some(refresh_token)).await?;
    if !sessions.iter().any(|session| session.current) {
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    }
    Ok(sessions)
}

/// Hold the account row exclusively before revoking its sessions.
///
/// Rotation holds this row shared (see `refresh_token`), so taking it here waits
/// for any rotation already running and keeps new ones out until the revocation
/// commits. The revocation's own statements then run after the in-flight
/// rotation has inserted its successor, and revoke it with the rest. Paths that
/// update the account row before touching `refresh_tokens` (a password change or
/// reset) already hold this lock and do not need to call it.
async fn lock_account_for_revocation(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Cancel every pending action that an older credential authorised.
///
/// Called by a password change, a password reset and "sign out everywhere":
/// each is how an owner takes the account back, and each would be incomplete
/// while a link or a device registered by someone else kept working.
///
/// H03 from the September audit. Changing or resetting a password revoked
/// sessions but left `email_change_tokens` alone, so a link requested with the
/// old password stayed valid across the recovery meant to end the compromise.
/// Confirming it afterwards moved the account's email — and with it, the
/// recovery address — to whoever asked for it.
///
/// Runs inside the caller's transaction, so the credential change and the
/// cancellation commit together or not at all. A partial version of this would
/// be worse than none: it would report a recovery that had not fully happened.
async fn cancel_pending_credential_actions(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE email_change_tokens SET consumed_at = NOW()
         WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

    // The other direction, and the audit is right that it matters: a reset link
    // already sent to the address being replaced must not survive the move.
    sqlx::query(
        "UPDATE password_reset_tokens SET consumed_at = NOW()
         WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

    // Two capabilities that outlive a session on purpose, and so outlived
    // recovery too. Both were reachable without one, which is exactly what made
    // them worth taking: revoking every session and changing the password left
    // whoever had held the account still reading it.
    //
    // The calendar feed URL is a bearer token in a link. Anyone holding it gets
    // the owner's watchlist and upcoming episodes, indefinitely, from a route
    // that never sees a session. Disabled rather than rotated — a new URL the
    // owner does not know about is not better than none, and the settings
    // screen shows the feature as off, which is the prompt to re-enable it and
    // re-subscribe.
    sqlx::query(
        "UPDATE users SET calendar_feed_token_hash = NULL, updated_at = NOW()
         WHERE id = $1 AND calendar_feed_token_hash IS NOT NULL",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

    // Push registrations are the same shape: a device token plus a secret, held
    // by the device, honoured without a session. A device registered while the
    // account was held keeps receiving what the owner is watching.
    //
    // This takes the owner's own device with it. That is the only way to take
    // the other one, and it costs a re-registration the client already performs
    // on its own: `syncReleaseNotifications` runs whenever the app has an
    // authenticated user, so the owner's notifications come back by themselves.
    sqlx::query("DELETE FROM push_devices WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

/// Revoke a single session by id. Scoped to the owner so one user cannot revoke
/// another's session; a missing/foreign id yields NotFound (no enumeration).
pub async fn revoke_session(
    pool: &PgPool,
    config: &Config,
    client: &ClientInfo,
    user_id: Uuid,
    session_id: Uuid,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    // `session_id` addresses one refresh_tokens row, but revocation addresses
    // the family that row belongs to — that is the identity the access token
    // carries, and the one that survives rotation.
    //
    // The row is resolved to a family and nothing more. It is deliberately not
    // required to be live: the interface lists sessions, the device rotates,
    // and the owner then clicks revoke on a row that has since been consumed.
    // Refusing that click was the bug — it reported success while revoking a
    // link the device had already replaced.
    let family_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT family_id FROM refresh_tokens WHERE id = $1 AND user_id = $2",
    )
    .bind(session_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(family_id) = family_id else {
        return Err(AppError::NotFound("Session not found".to_string()));
    };

    // Consumed is not the same as ended, and the difference is the whole fix.
    // A row the device has already rotated past is a live session addressed by
    // an older name — revoke it. A family that has already been revoked has
    // nothing left to end, and saying so is the existing contract.
    let already_revoked = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM revoked_refresh_families
             WHERE user_id = $1 AND family_id = $2
         )",
    )
    .bind(user_id)
    .bind(family_id)
    .fetch_one(&mut *tx)
    .await?;
    if already_revoked {
        return Err(AppError::NotFound("Session not found".to_string()));
    }

    // Every link in the chain, not the one that was named.
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = NOW()
         WHERE user_id = $1 AND family_id = $2 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .bind(family_id)
    .execute(&mut *tx)
    .await?;

    // And durably, because a rotation committing right now inserts a successor
    // the statement above could not see. Rotation checks this before issuing.
    sqlx::query(
        "INSERT INTO revoked_refresh_families (user_id, family_id, expires_at)
         VALUES ($1, $2, NOW() + make_interval(days => $3::int))
         ON CONFLICT (user_id, family_id) DO UPDATE
             SET revoked_at = NOW(), expires_at = EXCLUDED.expires_at",
    )
    .bind(user_id)
    .bind(family_id)
    .bind(i32::try_from(config.jwt_refresh_expiry_days).unwrap_or(90))
    .execute(&mut *tx)
    .await?;

    revocation::revoke_sessions(&mut tx, &[family_id]).await?;
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::SessionRevoked,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    log::info!("audit: session revoked user_id={user_id} session_id={session_id}");

    Ok(())
}

/// Revoke every active session for the user ("sign out everywhere").
pub async fn logout_all_sessions(
    pool: &PgPool,
    client: &ClientInfo,
    user_id: Uuid,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    lock_account_for_revocation(&mut tx, user_id).await?;
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    // "Sign out everywhere" is the control someone reaches for when they think
    // an account is compromised, so it uses the account-wide cutoff rather than
    // enumerating sessions. The cutoff refuses every access token this account
    // issued, which is strictly more complete: enumerating would miss a session
    // whose refresh row cap_active_refresh_tokens has already deleted, leaving
    // no id to name while its access token is still alive.
    revocation::revoke_user(&mut tx, user_id).await?;
    // Sessions were only half of it. The calendar feed URL and push
    // registrations work without a session, so a token held for a moment was
    // enough to mint either, and both kept delivering the owner's titles and
    // air dates after this button. A pending email change or reset link goes
    // the same way: the owner who pressed this can ask again.
    cancel_pending_credential_actions(&mut tx, user_id).await?;
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::AllSessionsRevoked,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;

    log::info!("audit: all sessions revoked user_id={user_id}");

    Ok(())
}

async fn cap_active_refresh_tokens(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), AppError> {
    // The cap is on sessions (families), not on rows. A retry inside the refresh
    // grace window mints a second live token in the same family, and counting
    // rows let a burst of those retries push every other device off the account.
    //
    // An evicted session is ended the way any other is, not merely forgotten.
    // Deleting only its live row left three things behind: its access token,
    // still good for up to fifteen minutes while the session no longer appeared
    // in the list the owner revokes from; and its rotated rows, so a retry of
    // the token it had just rotated past fell inside the grace window and
    // brought the session back. Every row of the family goes, consumed ones
    // included, so any token it ever held is simply unknown — a clean 401, never
    // the reuse alarm. Recording the family as revoked instead would have turned
    // that same retry into the alarm, and signed every other device out over a
    // session this cap ended on purpose.
    let evicted = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT family_id FROM refresh_tokens
        WHERE user_id = $1 AND consumed_at IS NULL AND revoked_at IS NULL
        GROUP BY family_id
        ORDER BY max(created_at) DESC
        OFFSET 5"#,
    )
    .bind(user_id)
    .fetch_all(&mut **tx)
    .await?;
    if evicted.is_empty() {
        return Ok(());
    }

    sqlx::query("DELETE FROM refresh_tokens WHERE user_id = $1 AND family_id = ANY($2)")
        .bind(user_id)
        .bind(&evicted)
        .execute(&mut **tx)
        .await?;
    revocation::revoke_sessions(tx, &evicted).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_codes_carry_80_bits_in_the_familiar_shape() {
        let codes: Vec<String> = (0..200).map(|_| generate_recovery_code()).collect();
        for code in &codes {
            let groups: Vec<&str> = code.split('-').collect();
            assert_eq!(groups.len(), 4, "{code}");
            assert!(groups.iter().all(|group| group.len() == 4), "{code}");
            // Sixteen characters of a 32-letter alphabet: 16 * 5 = 80 bits.
            assert!(
                code.chars()
                    .filter(|ch| *ch != '-')
                    .all(|ch| matches!(ch, 'a'..='z' | '2'..='7')),
                "{code}"
            );
        }
        let distinct: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(distinct.len(), codes.len());
        // The old generator only ever produced hex. Two hundred base32 codes
        // without a letter past `f` would be a 1-in-10^150 accident.
        assert!(codes
            .iter()
            .any(|code| code.chars().any(|ch| matches!(ch, 'g'..='z'))));
    }

    #[test]
    fn a_recovery_code_matches_however_it_is_typed() {
        let stored = "abcd-efgh-ijkl-mn23";
        for typed in [
            "abcd-efgh-ijkl-mn23",
            "ABCD-EFGH-IJKL-MN23",
            "abcdefghijklmn23",
            " abcd efgh ijkl mn23 ",
        ] {
            assert_eq!(normalize_recovery_code(typed), stored, "{typed:?}");
        }
        // A code issued before base32 normalizes to what was stored for it.
        assert_eq!(
            normalize_recovery_code("0a1b-2c3d-4e5f-6789"),
            "0a1b-2c3d-4e5f-6789"
        );
        assert_eq!(
            normalize_recovery_code("0A1B2C3D4E5F6789"),
            "0a1b-2c3d-4e5f-6789"
        );
        // Anything else is passed through and simply fails to match.
        assert_eq!(normalize_recovery_code(" 123456 "), "123456");
    }

    #[test]
    fn test_normalize_email_lowercases_and_trims() {
        assert_eq!(normalize_email("  Test@Example.COM  "), "test@example.com");
    }

    #[test]
    fn test_normalize_email_idempotent() {
        let once = normalize_email("user@example.com");
        assert_eq!(normalize_email(&once), once);
    }
}
