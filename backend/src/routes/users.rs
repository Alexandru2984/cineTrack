use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;

use actix_web::{web, HttpRequest, HttpResponse};
use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::config::Config;
use crate::dto::common::PaginationParams;
use crate::dto::report::BlockedUserResponse;
use crate::dto::social::*;
use crate::dto::user::*;
use crate::errors::AppError;
use crate::middleware::auth::require_auth;
use crate::models::User;
use crate::services::storage::StorageService;
use crate::services::{notifications, quota};

#[derive(sqlx::FromRow)]
struct ActivityRow {
    id: Uuid,
    user_id: Uuid,
    username: String,
    avatar_url: Option<String>,
    tmdb_id: i32,
    media_title: String,
    media_type: String,
    poster_path: Option<String>,
    episode_id: Option<Uuid>,
    episode_name: Option<String>,
    season_number: Option<i32>,
    episode_number: Option<i32>,
    timestamp: chrono::DateTime<chrono::Utc>,
}

#[derive(sqlx::FromRow)]
struct UserSearchRow {
    id: Uuid,
    username: String,
    avatar_url: Option<String>,
    bio: Option<String>,
    is_public: bool,
    followers_count: Option<i64>,
    follow_status: Option<String>,
}

impl From<UserSearchRow> for UserSearchResult {
    fn from(row: UserSearchRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            avatar_url: row.avatar_url,
            bio: row.bio,
            is_public: row.is_public,
            followers_count: row.followers_count,
            follow_status: row.follow_status,
        }
    }
}

impl From<ActivityRow> for ActivityItem {
    fn from(row: ActivityRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            username: row.username,
            avatar_url: row.avatar_url,
            action: "watched".to_string(),
            tmdb_id: row.tmdb_id,
            media_title: row.media_title,
            media_type: row.media_type,
            poster_path: row.poster_path,
            episode_id: row.episode_id,
            episode_name: row.episode_name,
            season_number: row.season_number,
            episode_number: row.episode_number,
            timestamp: row.timestamp,
        }
    }
}

#[derive(serde::Deserialize)]
struct ActivityFeedParams {
    limit: Option<u32>,
    before: Option<chrono::DateTime<chrono::Utc>>,
    before_id: Option<Uuid>,
}

impl ActivityFeedParams {
    fn limit(&self) -> i64 {
        self.limit.unwrap_or(20).clamp(1, 100) as i64
    }

    fn cursor(&self) -> Result<Option<(chrono::DateTime<chrono::Utc>, Uuid)>, AppError> {
        match (self.before, self.before_id) {
            (Some(timestamp), Some(id)) => Ok(Some((timestamp, id))),
            (None, None) => Ok(None),
            _ => Err(AppError::BadRequest(
                "Both before and before_id are required for activity pagination".to_string(),
            )),
        }
    }
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/users")
            .route("/me", web::patch().to(update_profile))
            .route("/me", web::delete().to(delete_account))
            .route("/me/export", web::post().to(export_account_data))
            .route("/me/followers", web::get().to(my_followers))
            .route("/me/following", web::get().to(my_following))
            .route("/me/blocks", web::get().to(my_blocks))
            .route("/me/feed", web::get().to(my_activity_feed))
            .route("/me/follow-requests", web::get().to(my_follow_requests))
            .route(
                "/me/follow-requests/{follower_id}/accept",
                web::post().to(accept_follow_request),
            )
            .route(
                "/me/follow-requests/{follower_id}",
                web::delete().to(reject_follow_request),
            )
            .route("/search", web::get().to(search_users))
            .route("/{username}/followers", web::get().to(profile_followers))
            .route("/{username}/following", web::get().to(profile_following))
            .route("/{username}/activity", web::get().to(get_user_activity))
            .route("/{username}/block", web::post().to(block_user))
            .route("/{username}/block", web::delete().to(unblock_user))
            .route("/{username}/follow", web::post().to(follow_user))
            .route("/{username}/follow", web::delete().to(unfollow_user))
            .route("/{username}", web::get().to(get_profile)),
    );
}

fn escaped_prefix_pattern(fragment: &str) -> String {
    let mut pattern = String::with_capacity(fragment.len() + 1);
    for character in fragment.chars() {
        if matches!(character, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(character.to_ascii_lowercase());
    }
    pattern.push('%');
    pattern
}

async fn search_users(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    params: web::Query<UserSearchParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    params.validate()?;

    let query = params.q.trim().to_ascii_lowercase();
    let pattern = escaped_prefix_pattern(&query);
    let limit = params.limit_val();
    let mut rows = sqlx::query_as::<_, UserSearchRow>(
        r#"SELECT u.id, u.username,
            CASE
                WHEN u.is_public OR u.id = $1 OR relationship.status = 'accepted'
                THEN u.avatar_url
                ELSE NULL
            END AS avatar_url,
            CASE
                WHEN u.is_public OR u.id = $1 OR relationship.status = 'accepted'
                THEN u.bio
                ELSE NULL
            END AS bio,
            u.is_public,
            CASE
                WHEN u.is_public OR u.id = $1 OR relationship.status = 'accepted'
                THEN COALESCE(follower_count.total, 0)
                ELSE NULL
            END AS followers_count,
            relationship.status AS follow_status
        FROM users u
        LEFT JOIN follows relationship
            ON relationship.follower_id = $1
            AND relationship.following_id = u.id
        LEFT JOIN LATERAL (
            SELECT COUNT(*) AS total
            FROM follows follower
            WHERE follower.following_id = u.id AND follower.status = 'accepted'
        ) follower_count ON TRUE
        WHERE LOWER(u.username) LIKE $2 ESCAPE '\'
          AND NOT EXISTS (
              SELECT 1
              FROM user_blocks block
              WHERE
                  (block.blocker_id = $1 AND block.blocked_id = u.id)
                  OR
                  (block.blocker_id = u.id AND block.blocked_id = $1)
          )
        ORDER BY (LOWER(u.username) = $3) DESC, LOWER(u.username), u.id
        LIMIT $4 OFFSET $5"#,
    )
    .bind(user_id)
    .bind(pattern)
    .bind(query)
    .bind(limit + 1)
    .bind(params.offset())
    .fetch_all(pool.get_ref())
    .await?;

    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    Ok(HttpResponse::Ok().json(UserSearchResponse {
        results: rows.into_iter().map(Into::into).collect(),
        page: params.page_val(),
        has_more,
    }))
}

async fn get_profile(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let username = path.into_inner();
    let current_user_id = require_auth(&req).await.ok();

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE LOWER(username) = LOWER($1)")
        .bind(&username)
        .fetch_optional(pool.get_ref())
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if let Some(viewer_id) = current_user_id.filter(|viewer_id| *viewer_id != user.id) {
        if crate::services::community_safety::interaction_is_blocked(
            pool.get_ref(),
            viewer_id,
            user.id,
        )
        .await?
        {
            return Err(AppError::NotFound("User not found".to_string()));
        }
    }

    let followers_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM follows WHERE following_id = $1 AND status = 'accepted'",
    )
    .bind(user.id)
    .fetch_one(pool.get_ref())
    .await?;

    let following_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM follows WHERE follower_id = $1 AND status = 'accepted'",
    )
    .bind(user.id)
    .fetch_one(pool.get_ref())
    .await?;

    let (follow_status, is_followed_by) =
        if let Some(uid) = current_user_id.filter(|uid| *uid != user.id) {
            sqlx::query_as::<_, (Option<String>, bool)>(
                r#"SELECT
                (SELECT status FROM follows WHERE follower_id = $1 AND following_id = $2),
                EXISTS(
                    SELECT 1 FROM follows
                    WHERE follower_id = $2 AND following_id = $1 AND status = 'accepted'
                )"#,
            )
            .bind(uid)
            .bind(user.id)
            .fetch_one(pool.get_ref())
            .await?
        } else {
            (None, false)
        };
    let is_following = follow_status.as_deref() == Some("accepted");
    let can_view_private_details = user.is_public
        || current_user_id == Some(user.id)
        || (current_user_id.is_some() && is_following);

    // Without a session, a private account shows only that it exists and is
    // private: no account id and no creation time, as the link preview card
    // does. Signed-in viewers keep the id, which reporting the account needs.
    let anonymous_outsider = current_user_id.is_none() && !can_view_private_details;
    Ok(HttpResponse::Ok().json(PublicUserProfile {
        id: (!anonymous_outsider).then_some(user.id),
        username: user.username,
        avatar_url: if can_view_private_details {
            user.avatar_url
        } else {
            None
        },
        bio: if can_view_private_details {
            user.bio
        } else {
            None
        },
        is_public: user.is_public,
        // Private profiles keep their follow graph size hidden from
        // unapproved viewers, consistent with bio/avatar/activity.
        followers_count: can_view_private_details.then_some(followers_count),
        following_count: can_view_private_details.then_some(following_count),
        is_following,
        is_followed_by,
        follow_status,
        can_view_activity: can_view_private_details,
        created_at: (!anonymous_outsider).then_some(user.created_at),
    }))
}

async fn update_profile(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    body: web::Json<UpdateProfileRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    crate::services::legal::require_current_terms(pool.get_ref(), user_id).await?;
    let data = body.into_inner();

    if data.is_public == Some(true) {
        crate::services::auth::require_verified_email(pool.get_ref(), user_id).await?;
    }

    let mut tx = pool.begin().await?;
    let user = sqlx::query_as::<_, User>(
        r#"UPDATE users SET
            username = COALESCE($2, username),
            bio = COALESCE($3, bio),
            is_public = COALESCE($4, is_public),
            updated_at = NOW()
        WHERE id = $1 RETURNING *"#,
    )
    .bind(user_id)
    .bind(&data.username)
    .bind(&data.bio)
    .bind(data.is_public)
    .fetch_one(&mut *tx)
    .await?;

    if data.is_public == Some(true) {
        let accepted_followers = sqlx::query_scalar::<_, Uuid>(
            "UPDATE follows SET status = 'accepted', updated_at = NOW()
             WHERE following_id = $1 AND status = 'pending'
             RETURNING follower_id",
        )
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        if !accepted_followers.is_empty() {
            notifications::remove_many(
                &mut tx,
                user_id,
                &accepted_followers,
                notifications::FOLLOW_REQUEST,
            )
            .await?;
            notifications::upsert_many(
                &mut tx,
                &accepted_followers,
                user_id,
                notifications::FOLLOW_ACCEPTED,
            )
            .await?;
            log::info!(
                "audit: accepted pending follow requests after profile became public user_id={user_id} count={}",
                accepted_followers.len()
            );
        }
    }
    tx.commit().await?;

    Ok(HttpResponse::Ok().json(crate::dto::auth::UserResponse::from(user)))
}

/// How many account exports may be building at once.
///
/// An export materialises the account's collections as JSON before any of it
/// is written to the response, so the cost is paid in memory and paid per
/// concurrent request. See the note in `export_account_data` for the
/// measurement this number comes from.
const MAX_CONCURRENT_EXPORTS: usize = 2;

static EXPORT_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_EXPORTS)));

/// The slot pool, so a test can hold it and observe the refusal.
pub fn export_slots() -> Arc<Semaphore> {
    Arc::clone(&EXPORT_SLOTS)
}

/// Return a repeatable-read snapshot of the account's portable data. Secrets
/// that grant access (password/token hashes, TOTP material, recovery codes,
/// push tokens, and unregister secrets) are deliberately never selected.
async fn export_account_data(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    body: web::Json<DataExportRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;

    // Measured, not assumed: eight of these at once, on an account with sixty
    // thousand history rows, peaked at 693 MiB. The container has 512, so that
    // is the whole API dying — for everyone, from one member pressing a button
    // twice, and well under the hundred-thousand-event quota an account is
    // allowed to reach.
    //
    // Imports and object reads were bounded for this reason; this route
    // materialises whole collections as JSON and was not. Two at a time, the
    // same shape as imports: refusing early costs a caller a retry, refusing
    // late costs everybody the process.
    //
    // The password check below is deliberately after this. It is the expensive
    // part, and a request that cannot proceed should not spend an Argon2
    // verification first.
    let _permit = Arc::clone(&EXPORT_SLOTS).try_acquire_owned().map_err(|_| {
        AppError::TooManyRequests(
            "Another export is already running; try again in a moment".to_string(),
        )
    })?;
    let _place = crate::utils::password::claim_password_request(
        crate::middleware::rate_limit::client_ip(&req),
    )?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool.get_ref())
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    crate::services::auth::confirm_sensitive_action(
        pool.get_ref(),
        config.get_ref(),
        &user,
        &body.password,
        body.totp_code.as_deref(),
    )
    .await?;

    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;

    let account = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'username', username,
            'email', email,
            'avatar_url', avatar_url,
            'bio', bio,
            'is_public', is_public,
            'email_verified', email_verified,
            'two_factor_enabled', totp_enabled,
            'terms_accepted_version', terms_accepted_version,
            'terms_accepted_at', terms_accepted_at,
            'created_at', created_at,
            'updated_at', updated_at
        ) FROM users WHERE id = $1"#,
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let library = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', um.id,
            'tmdb_id', m.tmdb_id,
            'media_type', m.media_type,
            'title', m.title,
            'status', um.status,
            'rating', um.rating,
            'review', um.review,
            'is_favorite', um.is_favorite,
            'started_at', um.started_at,
            'completed_at', um.completed_at,
            'created_at', um.created_at,
            'updated_at', um.updated_at
        )
        FROM user_media um
        JOIN media m ON m.id = um.media_id
        WHERE um.user_id = $1
        ORDER BY um.created_at, um.id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let watch_history = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', wh.id,
            'tmdb_id', m.tmdb_id,
            'media_type', m.media_type,
            'title', m.title,
            'season_number', s.season_number,
            'episode_number', e.episode_number,
            'episode_name', e.name,
            'watched_at', wh.watched_at,
            'date_known', wh.date_known,
            'created_at', wh.created_at
        )
        FROM watch_history wh
        JOIN media m ON m.id = wh.media_id
        LEFT JOIN episodes e ON e.id = wh.episode_id
        LEFT JOIN seasons s ON s.id = e.season_id
        WHERE wh.user_id = $1
        ORDER BY wh.watched_at, wh.id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let lists = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', l.id,
            'name', l.name,
            'description', l.description,
            'is_public', l.is_public,
            'created_at', l.created_at,
            'items', COALESCE((
                SELECT jsonb_agg(
                    jsonb_build_object(
                        'tmdb_id', m.tmdb_id,
                        'media_type', m.media_type,
                        'title', m.title,
                        'added_at', li.added_at
                    )
                    ORDER BY li.added_at, m.tmdb_id
                )
                FROM list_items li
                JOIN media m ON m.id = li.media_id
                WHERE li.list_id = l.id
            ), '[]'::jsonb)
        )
        FROM lists l
        WHERE l.user_id = $1
        ORDER BY l.created_at, l.id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let relationships = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'direction', CASE WHEN f.follower_id = $1 THEN 'following' ELSE 'follower' END,
            'username', other.username,
            'status', f.status,
            'created_at', f.created_at,
            'updated_at', f.updated_at
        )
        FROM follows f
        JOIN users other ON other.id = CASE
            WHEN f.follower_id = $1 THEN f.following_id
            ELSE f.follower_id
        END
        WHERE f.follower_id = $1 OR f.following_id = $1
        ORDER BY f.created_at, other.username"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    // The envelope, not just the plaintext column.
    //
    // An encrypted message has `body` NULL — the content is the ciphertext and
    // the fields needed to open it. Exporting only `body` produced a file where
    // every encrypted conversation was a list of nulls, which is the opposite
    // of what somebody downloading their data before deleting the account is
    // asking for. Hex rather than raw bytes so the file stays JSON.
    //
    // The private key is deliberately not here. It is wrapped by a recovery
    // code the member holds and nobody else has; putting it in a plain download
    // would turn one leaked file into the whole history.
    let direct_messages = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', message.id,
            'direction', CASE WHEN message.sender_id = $1 THEN 'sent' ELSE 'received' END,
            -- Not the name of an account that has blocked this one: an export
            -- is one more place a renamed account could be found by.
            'peer_username', CASE WHEN EXISTS(
                SELECT 1 FROM user_blocks hidden
                WHERE hidden.blocker_id = peer.id AND hidden.blocked_id = $1
            ) THEN NULL ELSE peer.username END,
            'body', message.body,
            'encrypted', message.ciphertext IS NOT NULL,
            'envelope', CASE WHEN message.ciphertext IS NULL THEN NULL ELSE jsonb_build_object(
                'ciphertext', encode(message.ciphertext, 'hex'),
                'nonce', encode(message.nonce, 'hex'),
                'sender_ephemeral_key', encode(message.sender_ephemeral_key, 'hex'),
                'sender_copy', encode(message.sender_copy, 'hex'),
                'sender_signing_key', encode(message.sender_signing_key, 'hex'),
                'franking_commitment', encode(message.franking_commitment, 'hex'),
                'franking_signature', encode(message.franking_signature, 'hex')
            ) END,
            'read_at', message.read_at,
            'created_at', message.created_at
        )
        FROM direct_messages message
        JOIN users peer ON peer.id = CASE
            WHEN message.sender_id = $1 THEN message.recipient_id
            ELSE message.sender_id
        END
        WHERE message.sender_id = $1 OR message.recipient_id = $1
        ORDER BY message.created_at, message.id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let episode_plans = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'tmdb_id', m.tmdb_id,
            'title', m.title,
            'season_number', s.season_number,
            'episode_number', e.episode_number,
            'episode_name', e.name,
            'created_at', ep.created_at
        )
        FROM episode_plans ep
        JOIN episodes e ON e.id = ep.episode_id
        JOIN seasons s ON s.id = e.season_id
        JOIN media m ON m.id = s.media_id
        WHERE ep.user_id = $1
        ORDER BY ep.created_at, m.tmdb_id, s.season_number, e.episode_number"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let episode_reactions = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'tmdb_id', m.tmdb_id,
            'title', m.title,
            'season_number', s.season_number,
            'episode_number', e.episode_number,
            'episode_name', e.name,
            'reaction', er.reaction,
            'created_at', er.created_at,
            'updated_at', er.updated_at
        )
        FROM episode_reactions er
        JOIN episodes e ON e.id = er.episode_id
        JOIN seasons s ON s.id = e.season_id
        JOIN media m ON m.id = s.media_id
        WHERE er.user_id = $1
        ORDER BY er.created_at, m.tmdb_id, s.season_number, e.episode_number"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let notifications = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', n.id,
            'kind', n.kind,
            'actor_username', actor.username,
            'title', m.title,
            'service', n.provider_name,
            'read_at', n.read_at,
            'created_at', n.created_at
        )
        FROM notifications n
        LEFT JOIN users actor ON actor.id = n.actor_id
        LEFT JOIN media m ON m.id = n.media_id
        WHERE n.user_id = $1
        ORDER BY n.created_at, n.id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let sessions = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'expires_at', expires_at,
            'created_at', created_at,
            'consumed_at', consumed_at,
            'revoked_at', revoked_at,
            'user_agent', user_agent,
            'ip_address', ip_address,
            'last_used_at', last_used_at
        )
        FROM refresh_tokens
        WHERE user_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let notification_devices = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'platform', platform,
            'app_version', app_version,
            'utc_offset_minutes', utc_offset_minutes,
            'enabled_at', enabled_at,
            'last_seen_at', last_seen_at,
            'created_at', created_at,
            'updated_at', updated_at
        )
        FROM push_devices
        WHERE user_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let import_jobs = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'source', source,
            'status', status,
            'totals', totals,
            'error', error,
            'created_at', created_at,
            'updated_at', updated_at
        )
        FROM import_jobs
        WHERE user_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let calendar_preferences = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'country_code', country_code,
            'updated_at', updated_at
        )
        FROM user_calendar_preferences
        WHERE user_id = $1"#,
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let oauth_accounts = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'provider', provider,
            'provider_user_id', provider_user_id,
            'created_at', created_at
        )
        FROM oauth_accounts
        WHERE user_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let security_activity = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'event_type', event_type,
            'user_agent', user_agent,
            'ip_address', ip_address,
            'created_at', created_at
        )
        FROM security_activity
        WHERE user_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let terms_acceptances = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'terms_version', terms_version,
            'accepted_at', accepted_at
        )
        FROM user_terms_acceptances
        WHERE user_id = $1
        ORDER BY accepted_at, terms_version"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let blocks = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'blocked_user_id', blocked.id,
            'blocked_username', CASE WHEN EXISTS(
                SELECT 1 FROM user_blocks back
                WHERE back.blocker_id = blocked.id AND back.blocked_id = $1
            ) THEN NULL ELSE blocked.username END,
            'created_at', block.created_at
        )
        FROM user_blocks block
        JOIN users blocked ON blocked.id = block.blocked_id
        WHERE block.blocker_id = $1
        ORDER BY block.created_at, block.blocked_id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let reports_submitted = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'target_type', target_type,
            'target_id', target_id,
            'reason', reason,
            'details', details,
            'status', status,
            'resolved_at', resolved_at,
            'created_at', created_at,
            'updated_at', updated_at
        )
        FROM user_reports
        WHERE reporter_id = $1
        ORDER BY created_at, id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    // Badges are earned by a member's own watching and shown on their profile,
    // and this is the only record of when each was awarded.
    //
    // It was missing, along with the dismissals below, and neither absence was
    // a decision anybody had written down. An audit found them by listing every
    // table with a `user_id` and subtracting the tables this function reads —
    // which is the only way a gap like this shows up, because the export looks
    // complete from the inside and no test asserts what it should contain.
    //
    // `media_id` is nullable here: some badges are for the account rather than
    // for one title, so the join has to be a left one or those rows vanish.
    let badges = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'badge_key', ub.badge_key,
            'tmdb_id', m.tmdb_id,
            'media_type', m.media_type,
            'title', m.title,
            'earned_at', ub.earned_at
        )
        FROM user_badges ub
        LEFT JOIN media m ON m.id = ub.media_id
        WHERE ub.user_id = $1
        ORDER BY ub.earned_at, ub.badge_key"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    // "Stop recommending this to me". Stated by the member, acted on by
    // discovery every time it builds a row, and held nowhere else.
    let discovery_dismissals = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'tmdb_id', m.tmdb_id,
            'media_type', m.media_type,
            'title', m.title,
            'created_at', dd.created_at
        )
        FROM discovery_dismissals dd
        JOIN media m ON m.id = dd.media_id
        WHERE dd.user_id = $1
        ORDER BY dd.created_at, dd.media_id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    // The name is what the last look at a title called it; a service nothing on
    // their list was ever on has only its id.
    let streaming_services = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'provider_id', mine.provider_id,
            'name', (
                SELECT streaming.provider_name
                FROM media_availability streaming
                WHERE streaming.provider_id = mine.provider_id
                LIMIT 1
            ),
            'added_at', mine.added_at
        )
        FROM user_streaming_services mine
        WHERE mine.user_id = $1
        ORDER BY mine.added_at, mine.provider_id"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    // What the member currently has public, and under which address.
    let recap_shares = sqlx::query_scalar::<_, serde_json::Value>(
        r#"SELECT jsonb_build_object(
            'id', id,
            'year', year,
            'show_username', show_username,
            'created_at', created_at
        )
        FROM recap_shares
        WHERE user_id = $1
        ORDER BY year"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let client = crate::routes::auth::client_info(&req);
    let mut activity_tx = pool.begin().await?;
    crate::services::security_activity::record_in_transaction(
        &mut activity_tx,
        user_id,
        crate::services::security_activity::SecurityActivityKind::AccountDataExported,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;
    activity_tx.commit().await?;

    log::info!("audit: account data exported user_id={user_id}");
    crate::metrics::record_product_action(crate::metrics::ProductAction::AccountDataExported);
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::AccountDataExported);

    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .insert_header(("Pragma", "no-cache"))
        .insert_header(("X-Content-Type-Options", "nosniff"))
        .insert_header((
            "Content-Disposition",
            "attachment; filename=\"vazute-account-export.json\"",
        ))
        .json(AccountDataExport {
            format_version: 5,
            exported_at: chrono::Utc::now(),
            account,
            library,
            watch_history,
            lists,
            relationships,
            direct_messages,
            episode_plans,
            episode_reactions,
            notifications,
            sessions,
            notification_devices,
            import_jobs,
            calendar_preferences,
            oauth_accounts,
            security_activity,
            terms_acceptances,
            blocks,
            reports_submitted,
            badges,
            discovery_dismissals,
            recap_shares,
            streaming_services,
        }))
}

/// Permanently delete the authenticated user's account. Requires re-entering
/// the password; all related rows are removed via ON DELETE CASCADE, and the
/// refresh cookie is cleared so the now-orphaned session ends cleanly.
async fn delete_account(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    storage: web::Data<Option<StorageService>>,
    req: HttpRequest,
    body: web::Json<DeleteAccountRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    let _place = crate::utils::password::claim_password_request(
        crate::middleware::rate_limit::client_ip(&req),
    )?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool.get_ref())
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    crate::services::auth::confirm_sensitive_action(
        pool.get_ref(),
        config.get_ref(),
        &user,
        &body.password,
        body.totp_code.as_deref(),
    )
    .await?;

    // Stored objects first, and outside the transaction. This used to run with
    // the account row locked, so a slow object store held a database
    // connection — out of a pool of twenty — for as long as its calls took,
    // several of them at up to thirty seconds each. Before the delete rather
    // than after it, so a store that cannot be reached still refuses the request
    // instead of deleting the account and leaving its picture behind.
    if let Some(store) = storage.get_ref() {
        store
            .delete_avatar_variants(user_id)
            .await
            .map_err(|error| {
                log::error!("account avatar cleanup failed user_id={user_id}: {error:#}");
                AppError::ServiceUnavailable(
                    "Stored account data could not be deleted. Try again later.".to_string(),
                )
            })?;
    } else if user.avatar_url.is_some() {
        return Err(AppError::ServiceUnavailable(
            "Stored account data could not be deleted. Try again later.".to_string(),
        ));
    }

    let mut tx = pool.begin().await?;
    let current = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    // A picture uploaded between the cleanup above and this lock would outlive
    // the account. Rare — it takes a second device racing the delete — and
    // refusing costs only a retry, which then removes the new one too.
    if current.avatar_url != user.avatar_url {
        return Err(AppError::Conflict(
            "Your profile changed while it was being deleted. Try again.".to_string(),
        ));
    }

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    // The cascade takes the refresh tokens, but an access token already issued is
    // checked only against its signature and the revocation cache. Without this it
    // kept answering for up to its full lifetime after the account was gone, with
    // the same reach any other session of a deleted account would have.
    crate::services::revocation::revoke_user(&mut tx, user_id).await?;
    tx.commit().await?;

    log::info!("audit: account deleted user_id={user_id}");
    crate::metrics::record_security_event(crate::metrics::SecurityEvent::AccountDeleted);

    Ok(HttpResponse::Ok()
        .cookie_0_18(crate::routes::auth::clear_refresh_cookie(config.get_ref()))
        .json(serde_json::json!({"message": "Account deleted"})))
}

async fn follow_user(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let username = path.into_inner();

    crate::services::auth::require_verified_email(pool.get_ref(), user_id).await?;
    crate::services::legal::require_current_terms(pool.get_ref(), user_id).await?;

    let mut tx = pool.begin().await?;
    let target = sqlx::query_as::<_, User>(
        "SELECT * FROM users WHERE LOWER(username) = LOWER($1) FOR SHARE",
    )
    .bind(&username)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if target.id == user_id {
        return Err(AppError::BadRequest("Cannot follow yourself".to_string()));
    }

    let requested_status = if target.is_public {
        "accepted"
    } else {
        "pending"
    };
    quota::lock_social_relationship_writes(&mut tx, user_id, target.id).await?;
    if crate::services::community_safety::interaction_is_blocked_in_tx(&mut tx, user_id, target.id)
        .await?
    {
        return Err(AppError::NotFound("User not found".to_string()));
    }

    let existing_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM follows WHERE follower_id = $1 AND following_id = $2",
    )
    .bind(user_id)
    .bind(target.id)
    .fetch_optional(&mut *tx)
    .await?;

    if existing_status.is_none() {
        let outgoing_count =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM follows WHERE follower_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        quota::ensure_social_relationship_capacity(outgoing_count, 1)?;

        if requested_status == "pending" {
            let pending_count = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM follows WHERE following_id = $1 AND status = 'pending'",
            )
            .bind(target.id)
            .fetch_one(&mut *tx)
            .await?;
            quota::ensure_pending_follow_request_capacity(pending_count, 1)?;
        }
    }

    let status = sqlx::query_scalar::<_, String>(
        r#"INSERT INTO follows (follower_id, following_id, status)
        VALUES ($1, $2, $3)
        ON CONFLICT (follower_id, following_id) DO UPDATE SET
            status = CASE
                WHEN follows.status = 'accepted' THEN 'accepted'
                ELSE EXCLUDED.status
            END,
            updated_at = NOW()
        RETURNING status"#,
    )
    .bind(user_id)
    .bind(target.id)
    .bind(requested_status)
    .fetch_one(&mut *tx)
    .await?;
    if existing_status.as_deref() != Some(status.as_str()) {
        if status == "pending" {
            notifications::upsert(&mut tx, target.id, user_id, notifications::FOLLOW_REQUEST)
                .await?;
        } else {
            notifications::remove(&mut tx, target.id, user_id, notifications::FOLLOW_REQUEST)
                .await?;
            notifications::upsert(&mut tx, target.id, user_id, notifications::NEW_FOLLOWER).await?;
        }
    }
    let notified_target = existing_status.as_deref() != Some(status.as_str());
    tx.commit().await?;

    // After the commit, so a rolled-back follow cannot wake anybody.
    if notified_target {
        crate::services::events::publish(
            target.id,
            crate::services::events::UserEvent::NotificationsChanged,
        );
    }

    log::info!(
        "audit: follow relationship requested follower_id={user_id} following_id={} status={status}",
        target.id
    );
    let is_pending = status == "pending";
    let body = serde_json::json!({
        "message": if is_pending { "Follow request sent" } else { "Followed successfully" },
        "status": status,
    });
    if is_pending {
        Ok(HttpResponse::Accepted().json(body))
    } else {
        Ok(HttpResponse::Ok().json(body))
    }
}

async fn unfollow_user(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let username = path.into_inner();

    let mut tx = pool.begin().await?;
    let target = sqlx::query_as::<_, User>("SELECT * FROM users WHERE LOWER(username) = LOWER($1)")
        .bind(&username)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    quota::lock_social_relationship_writes(&mut tx, user_id, target.id).await?;

    let removed_status = sqlx::query_scalar::<_, String>(
        "DELETE FROM follows WHERE follower_id = $1 AND following_id = $2 RETURNING status",
    )
    .bind(user_id)
    .bind(target.id)
    .fetch_optional(&mut *tx)
    .await?;
    if removed_status.as_deref() == Some("pending") {
        notifications::remove(&mut tx, target.id, user_id, notifications::FOLLOW_REQUEST).await?;
    }
    tx.commit().await?;

    let message = if removed_status.as_deref() == Some("pending") {
        "Follow request canceled"
    } else {
        "Unfollowed successfully"
    };
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": message})))
}

async fn my_follow_requests(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let requests =
        sqlx::query_as::<_, (Uuid, String, Option<String>, chrono::DateTime<chrono::Utc>)>(
            r#"SELECT u.id, u.username,
            CASE WHEN u.is_public THEN u.avatar_url ELSE NULL END,
            f.created_at
        FROM follows f
        JOIN users u ON u.id = f.follower_id
        WHERE f.following_id = $1 AND f.status = 'pending'
        ORDER BY f.created_at DESC, f.follower_id
        LIMIT $2 OFFSET $3"#,
        )
        .bind(user_id)
        .bind(pagination.limit_val())
        .bind(pagination.offset())
        .fetch_all(pool.get_ref())
        .await?;

    let response: Vec<FollowRequestResponse> = requests
        .into_iter()
        .map(
            |(user_id, username, avatar_url, requested_at)| FollowRequestResponse {
                user_id,
                username,
                avatar_url,
                requested_at,
            },
        )
        .collect();
    Ok(HttpResponse::Ok().json(response))
}

async fn my_blocks(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    // A private account's avatar is for its approved followers, and blocking
    // ends any follow between the two, so the blocker sees it only when the
    // account is public, the same rule the search results apply.
    let blocked = sqlx::query_as::<_, BlockedUserResponse>(
        // An account that has blocked the viewer back is listed by its handle:
        // blocking somebody who blocked you must not become a way to follow
        // their renames (see `community_safety::hidden_handle`).
        r#"SELECT blocked.id,
            CASE WHEN blocked_back.hidden THEN '~' || blocked.id::text
                 ELSE blocked.username END AS username,
            CASE WHEN blocked.is_public AND NOT blocked_back.hidden
                 THEN blocked.avatar_url END AS avatar_url,
            blocked_back.hidden AS identity_hidden,
            block.created_at AS blocked_at
        FROM user_blocks block
        JOIN users blocked ON blocked.id = block.blocked_id
        CROSS JOIN LATERAL (
            SELECT EXISTS(
                SELECT 1 FROM user_blocks back
                WHERE back.blocker_id = blocked.id AND back.blocked_id = $1
            ) AS hidden
        ) blocked_back
        WHERE block.blocker_id = $1
        ORDER BY block.created_at DESC, block.blocked_id
        LIMIT $2 OFFSET $3"#,
    )
    .bind(user_id)
    .bind(pagination.limit_val())
    .bind(pagination.offset())
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .insert_header(("Pragma", "no-cache"))
        .json(blocked))
}

async fn block_user(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let key = path.into_inner();
    let hidden_id = crate::services::community_safety::parse_hidden_handle(&key);
    let mut tx = pool.begin().await?;
    let target = sqlx::query_as::<_, User>(
        "SELECT * FROM users
         WHERE ($2::uuid IS NOT NULL AND id = $2)
            OR ($2::uuid IS NULL AND LOWER(username) = LOWER($1))
         FOR SHARE",
    )
    .bind(&key)
    .bind(hidden_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if target.id == user_id {
        return Err(AppError::BadRequest("Cannot block yourself".to_string()));
    }
    // The handle names an account that blocked the viewer, in the one place
    // they still meet it; it is not a way to act on accounts by id.
    if hidden_id.is_some() {
        let blocked_by_target = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2)",
        )
        .bind(target.id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        if !blocked_by_target {
            return Err(AppError::NotFound("User not found".to_string()));
        }
    }

    quota::lock_social_relationship_writes(&mut tx, user_id, target.id).await?;
    let already_blocked = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2
        )",
    )
    .bind(user_id)
    .bind(target.id)
    .fetch_one(&mut *tx)
    .await?;
    if !already_blocked {
        let block_count =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_blocks WHERE blocker_id = $1")
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?;
        if block_count >= crate::services::community_safety::MAX_BLOCKS_PER_USER {
            return Err(AppError::Conflict(
                "Blocked-account limit reached".to_string(),
            ));
        }
    }
    let created = sqlx::query(
        r#"INSERT INTO user_blocks (blocker_id, blocked_id)
        VALUES ($1, $2)
        ON CONFLICT DO NOTHING"#,
    )
    .bind(user_id)
    .bind(target.id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;

    sqlx::query(
        r#"DELETE FROM follows
        WHERE
            (follower_id = $1 AND following_id = $2)
            OR
            (follower_id = $2 AND following_id = $1)"#,
    )
    .bind(user_id)
    .bind(target.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"DELETE FROM notifications
        WHERE
            (user_id = $1 AND actor_id = $2)
            OR
            (user_id = $2 AND actor_id = $1)"#,
    )
    .bind(user_id)
    .bind(target.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    log::warn!(
        "audit: user blocked blocker_id={user_id} blocked_id={} created={created}",
        target.id
    );
    let response = serde_json::json!({
        "message": if created { "User blocked" } else { "User already blocked" },
        "blocked": true,
    });
    if created {
        Ok(HttpResponse::Created().json(response))
    } else {
        Ok(HttpResponse::Ok().json(response))
    }
}

async fn unblock_user(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let key = path.into_inner();
    // The block list names an account that blocked the viewer back by its
    // handle, so unblocking takes the handle too. The handle resolves only for
    // such an account, and only the viewer's own block row is ever removed.
    let hidden_id = crate::services::community_safety::parse_hidden_handle(&key);
    let mut tx = pool.begin().await?;
    let target_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users
         WHERE ($2::uuid IS NULL AND LOWER(username) = LOWER($1))
            OR ($2::uuid IS NOT NULL AND id = $2 AND EXISTS(
                   SELECT 1 FROM user_blocks back
                   WHERE back.blocker_id = users.id AND back.blocked_id = $3))
         FOR SHARE OF users",
    )
    .bind(&key)
    .bind(hidden_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    quota::lock_social_relationship_writes(&mut tx, user_id, target_id).await?;

    sqlx::query("DELETE FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2")
        .bind(user_id)
        .bind(target_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    log::warn!("audit: user unblocked blocker_id={user_id} blocked_id={target_id}");
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "message": "User unblocked",
        "blocked": false,
    })))
}

async fn accept_follow_request(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let follower_id = path.into_inner();
    crate::services::auth::require_verified_email(pool.get_ref(), user_id).await?;
    crate::services::legal::require_current_terms(pool.get_ref(), user_id).await?;
    let mut tx = pool.begin().await?;
    quota::lock_social_relationship_writes(&mut tx, follower_id, user_id).await?;
    if crate::services::community_safety::interaction_is_blocked_in_tx(
        &mut tx,
        follower_id,
        user_id,
    )
    .await?
    {
        return Err(AppError::NotFound("Follow request not found".to_string()));
    }
    let updated = sqlx::query(
        "UPDATE follows SET status = 'accepted', updated_at = NOW()
         WHERE follower_id = $1 AND following_id = $2 AND status = 'pending'",
    )
    .bind(follower_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if updated == 0 {
        return Err(AppError::NotFound("Follow request not found".to_string()));
    }
    notifications::remove(&mut tx, user_id, follower_id, notifications::FOLLOW_REQUEST).await?;
    notifications::upsert(
        &mut tx,
        follower_id,
        user_id,
        notifications::FOLLOW_ACCEPTED,
    )
    .await?;
    tx.commit().await?;
    crate::services::events::publish(
        follower_id,
        crate::services::events::UserEvent::NotificationsChanged,
    );
    log::info!("audit: follow request accepted follower_id={follower_id} following_id={user_id}");
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Follow request accepted"})))
}

async fn reject_follow_request(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let follower_id = path.into_inner();
    let mut tx = pool.begin().await?;
    quota::lock_social_relationship_writes(&mut tx, follower_id, user_id).await?;
    let deleted = sqlx::query(
        "DELETE FROM follows
         WHERE follower_id = $1 AND following_id = $2 AND status = 'pending'",
    )
    .bind(follower_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if deleted == 0 {
        return Err(AppError::NotFound("Follow request not found".to_string()));
    }
    notifications::remove(&mut tx, user_id, follower_id, notifications::FOLLOW_REQUEST).await?;
    tx.commit().await?;
    log::info!("audit: follow request rejected follower_id={follower_id} following_id={user_id}");
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Follow request rejected"})))
}

async fn my_followers(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let limit = pagination.limit_val();
    let offset = pagination.offset();

    let followers = sqlx::query_as::<_, (Uuid, String, Option<String>, Option<String>)>(
        r#"SELECT u.id, u.username,
            CASE WHEN u.is_public OR reciprocal.follower_id IS NOT NULL THEN u.avatar_url ELSE NULL END,
            CASE WHEN u.is_public OR reciprocal.follower_id IS NOT NULL THEN u.bio ELSE NULL END
        FROM users u
        JOIN follows f ON u.id = f.follower_id
        LEFT JOIN follows reciprocal
            ON reciprocal.follower_id = $1
            AND reciprocal.following_id = u.id
            AND reciprocal.status = 'accepted'
        WHERE f.following_id = $1 AND f.status = 'accepted'
        ORDER BY f.created_at DESC, f.follower_id
        LIMIT $2 OFFSET $3"#,
    )
    .bind(user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool.get_ref())
    .await?;

    let response: Vec<crate::dto::auth::UserSummary> = followers
        .into_iter()
        .map(
            |(id, username, avatar_url, bio)| crate::dto::auth::UserSummary {
                id,
                username,
                avatar_url,
                bio,
            },
        )
        .collect();
    Ok(HttpResponse::Ok().json(response))
}

async fn my_following(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let limit = pagination.limit_val();
    let offset = pagination.offset();

    let following = sqlx::query_as::<_, User>(
        r#"SELECT u.* FROM users u
        JOIN follows f ON u.id = f.following_id
        WHERE f.follower_id = $1 AND f.status = 'accepted'
        ORDER BY f.created_at DESC, f.following_id
        LIMIT $2 OFFSET $3"#,
    )
    .bind(user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool.get_ref())
    .await?;

    let response: Vec<crate::dto::auth::UserSummary> =
        following.into_iter().map(|u| u.into()).collect();
    Ok(HttpResponse::Ok().json(response))
}

#[derive(Clone, Copy)]
enum ConnectionList {
    Followers,
    Following,
}

async fn visible_connection_owner(
    pool: &PgPool,
    viewer_id: Uuid,
    username: &str,
) -> Result<User, AppError> {
    let owner = sqlx::query_as::<_, User>("SELECT * FROM users WHERE LOWER(username) = LOWER($1)")
        .bind(username)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if owner.id != viewer_id
        && crate::services::community_safety::interaction_is_blocked(pool, viewer_id, owner.id)
            .await?
    {
        return Err(AppError::NotFound("User not found".to_string()));
    }

    if !owner.is_public && owner.id != viewer_id {
        let follows_owner = sqlx::query_scalar::<_, bool>(
            r#"SELECT EXISTS(
                SELECT 1 FROM follows
                WHERE follower_id = $1 AND following_id = $2 AND status = 'accepted'
            )"#,
        )
        .bind(viewer_id)
        .bind(owner.id)
        .fetch_one(pool)
        .await?;

        if !follows_owner {
            return Err(AppError::Forbidden(
                "This follow list is private".to_string(),
            ));
        }
    }

    Ok(owner)
}

async fn profile_connections(
    pool: &PgPool,
    viewer_id: Uuid,
    username: &str,
    pagination: &PaginationParams,
    list: ConnectionList,
) -> Result<Vec<crate::dto::auth::UserSummary>, AppError> {
    let owner = visible_connection_owner(pool, viewer_id, username).await?;
    let query = match list {
        ConnectionList::Followers => {
            r#"SELECT u.id, u.username,
                CASE
                    WHEN u.is_public OR u.id = $1 OR viewer_relationship.status = 'accepted'
                    THEN u.avatar_url ELSE NULL
                END,
                CASE
                    WHEN u.is_public OR u.id = $1 OR viewer_relationship.status = 'accepted'
                    THEN u.bio ELSE NULL
                END
            FROM users u
            JOIN follows connection ON connection.follower_id = u.id
            LEFT JOIN follows viewer_relationship
                ON viewer_relationship.follower_id = $1
                AND viewer_relationship.following_id = u.id
            WHERE connection.following_id = $2
              AND connection.status = 'accepted'
              AND NOT EXISTS (
                  SELECT 1 FROM user_blocks block
                  WHERE (block.blocker_id = $1 AND block.blocked_id = u.id)
                     OR (block.blocker_id = u.id AND block.blocked_id = $1)
              )
            ORDER BY connection.created_at DESC, connection.follower_id
            LIMIT $3 OFFSET $4"#
        }
        ConnectionList::Following => {
            r#"SELECT u.id, u.username,
                CASE
                    WHEN u.is_public OR u.id = $1 OR viewer_relationship.status = 'accepted'
                    THEN u.avatar_url ELSE NULL
                END,
                CASE
                    WHEN u.is_public OR u.id = $1 OR viewer_relationship.status = 'accepted'
                    THEN u.bio ELSE NULL
                END
            FROM users u
            JOIN follows connection ON connection.following_id = u.id
            LEFT JOIN follows viewer_relationship
                ON viewer_relationship.follower_id = $1
                AND viewer_relationship.following_id = u.id
            WHERE connection.follower_id = $2
              AND connection.status = 'accepted'
              AND NOT EXISTS (
                  SELECT 1 FROM user_blocks block
                  WHERE (block.blocker_id = $1 AND block.blocked_id = u.id)
                     OR (block.blocker_id = u.id AND block.blocked_id = $1)
              )
            ORDER BY connection.created_at DESC, connection.following_id
            LIMIT $3 OFFSET $4"#
        }
    };

    let rows = sqlx::query_as::<_, (Uuid, String, Option<String>, Option<String>)>(query)
        .bind(viewer_id)
        .bind(owner.id)
        .bind(pagination.limit_val())
        .bind(pagination.offset())
        .fetch_all(pool)
        .await?;

    Ok(rows
        .into_iter()
        .map(
            |(id, username, avatar_url, bio)| crate::dto::auth::UserSummary {
                id,
                username,
                avatar_url,
                bio,
            },
        )
        .collect())
}

async fn profile_followers(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let viewer_id = require_auth(&req).await?;
    let users = profile_connections(
        pool.get_ref(),
        viewer_id,
        &path.into_inner(),
        &pagination,
        ConnectionList::Followers,
    )
    .await?;
    Ok(HttpResponse::Ok().json(users))
}

async fn profile_following(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let viewer_id = require_auth(&req).await?;
    let users = profile_connections(
        pool.get_ref(),
        viewer_id,
        &path.into_inner(),
        &pagination,
        ConnectionList::Following,
    )
    .await?;
    Ok(HttpResponse::Ok().json(users))
}

/// Returns user's recent watch activity. Respects is_public flag:
/// private users' activity is only visible to themselves or their followers.
async fn get_user_activity(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
    pagination: web::Query<PaginationParams>,
) -> Result<HttpResponse, AppError> {
    let username = path.into_inner();
    let current_user_id = require_auth(&req).await.ok();

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE LOWER(username) = LOWER($1)")
        .bind(&username)
        .fetch_optional(pool.get_ref())
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if let Some(viewer_id) = current_user_id.filter(|viewer_id| *viewer_id != user.id) {
        if crate::services::community_safety::interaction_is_blocked(
            pool.get_ref(),
            viewer_id,
            user.id,
        )
        .await?
        {
            return Err(AppError::NotFound("User not found".to_string()));
        }
    }

    if !can_view_private_user(pool.get_ref(), current_user_id, &user).await? {
        return Err(AppError::Forbidden(
            "This user's activity is private".to_string(),
        ));
    }

    let activities = sqlx::query_as::<_, ActivityRow>(
        r#"SELECT wh.id, wh.user_id, u.username, u.avatar_url, m.tmdb_id,
            m.title AS media_title, m.media_type, m.poster_path,
            wh.episode_id, e.name AS episode_name, s.season_number, e.episode_number,
            wh.watched_at AS timestamp
        FROM watch_history wh
        JOIN users u ON wh.user_id = u.id
        JOIN media m ON wh.media_id = m.id
        LEFT JOIN episodes e ON wh.episode_id = e.id
        LEFT JOIN seasons s ON e.season_id = s.id
        WHERE wh.user_id = $1 AND wh.date_known
        ORDER BY wh.watched_at DESC, wh.id DESC
        LIMIT $2 OFFSET $3"#,
    )
    .bind(user.id)
    .bind(pagination.limit_val())
    .bind(pagination.offset())
    .fetch_all(pool.get_ref())
    .await?;

    let items: Vec<ActivityItem> = activities.into_iter().map(Into::into).collect();

    Ok(HttpResponse::Ok().json(items))
}

/// Returns the authenticated user's activity and activity from accounts they
/// currently follow. Pending requests never grant access to private activity.
async fn my_activity_feed(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    params: web::Query<ActivityFeedParams>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let limit = params.limit();
    let cursor = params.cursor()?;
    let (before, before_id) = cursor.unzip();

    // Limiting each visible account before the final merge keeps the amount of
    // history considered proportional to the requested page and follow count.
    let activities = sqlx::query_as::<_, ActivityRow>(
        r#"WITH visible_users AS (
            SELECT $1::uuid AS user_id
            UNION ALL
            SELECT following_id
            FROM follows
            WHERE follower_id = $1 AND status = 'accepted'
        )
        SELECT recent.id, recent.user_id, u.username, u.avatar_url, m.tmdb_id,
            m.title AS media_title, m.media_type, m.poster_path,
            recent.episode_id, e.name AS episode_name, s.season_number, e.episode_number,
            recent.watched_at AS timestamp
        FROM visible_users visible
        CROSS JOIN LATERAL (
            SELECT wh.id, wh.user_id, wh.media_id, wh.episode_id, wh.watched_at
            FROM watch_history wh
            WHERE wh.user_id = visible.user_id
              AND wh.date_known
              AND (
                $3::timestamptz IS NULL
                OR (wh.watched_at, wh.id) < ($3::timestamptz, $4::uuid)
              )
            ORDER BY wh.watched_at DESC, wh.id DESC
            LIMIT $2
        ) recent
        JOIN users u ON recent.user_id = u.id
        JOIN media m ON recent.media_id = m.id
        LEFT JOIN episodes e ON recent.episode_id = e.id
        LEFT JOIN seasons s ON e.season_id = s.id
        ORDER BY recent.watched_at DESC, recent.id DESC
        LIMIT $2"#,
    )
    .bind(user_id)
    .bind(limit)
    .bind(before)
    .bind(before_id)
    .fetch_all(pool.get_ref())
    .await?;

    let items: Vec<ActivityItem> = activities.into_iter().map(Into::into).collect();
    Ok(HttpResponse::Ok().json(items))
}

async fn can_view_private_user(
    pool: &PgPool,
    current_user_id: Option<Uuid>,
    user: &User,
) -> Result<bool, AppError> {
    if user.is_public {
        return Ok(true);
    }

    let Some(uid) = current_user_id else {
        return Ok(false);
    };

    if uid == user.id {
        return Ok(true);
    }

    let is_follower = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM follows WHERE follower_id = $1 AND following_id = $2 AND status = 'accepted')",
    )
    .bind(uid)
    .bind(user.id)
    .fetch_one(pool)
    .await?;

    Ok(is_follower)
}
