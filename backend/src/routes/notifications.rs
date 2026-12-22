use actix_web::{web, HttpRequest, HttpResponse};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::dto::notification::{
    NotificationItem, NotificationListResponse, NotificationQuery, NotificationSubject,
};
use crate::errors::AppError;
use crate::middleware::auth::require_auth;

#[derive(sqlx::FromRow)]
struct NotificationRow {
    id: Uuid,
    kind: String,
    actor_id: Option<Uuid>,
    actor_username: Option<String>,
    actor_avatar_url: Option<String>,
    tmdb_id: Option<i32>,
    media_type: Option<String>,
    title: Option<String>,
    poster_path: Option<String>,
    provider_name: Option<String>,
    read_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl NotificationRow {
    /// `None` only for a row about neither a member nor a title, which
    /// `notifications_one_subject` does not let in.
    fn into_item(self) -> Option<NotificationItem> {
        let subject =
            if let (Some(actor_id), Some(actor_username)) = (self.actor_id, self.actor_username) {
                NotificationSubject::Member {
                    actor_id,
                    actor_username,
                    actor_avatar_url: self.actor_avatar_url,
                }
            } else {
                NotificationSubject::Title {
                    tmdb_id: self.tmdb_id?,
                    media_type: self.media_type?,
                    title: self.title?,
                    poster_path: self.poster_path,
                    service: self.provider_name?,
                }
            };
        Some(NotificationItem {
            id: self.id,
            kind: self.kind,
            subject,
            read_at: self.read_at,
            created_at: self.created_at,
        })
    }
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/notifications")
            .route("", web::get().to(list_notifications))
            .route("/read-all", web::post().to(mark_all_read))
            .route("/{id}/read", web::post().to(mark_read)),
    );
}

async fn list_notifications(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<NotificationQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    query.validate()?;
    let cursor = query.cursor()?;
    let (before, before_id) = cursor.unzip();
    let limit = query.limit_val();

    let unread_count = sqlx::query_scalar::<_, i64>(
        r#"SELECT COUNT(*)
        FROM notifications notification
        WHERE notification.user_id = $1
          AND notification.read_at IS NULL
          AND ($2 OR notification.media_id IS NULL)
          AND NOT EXISTS (
              SELECT 1
              FROM user_blocks block
              WHERE
                  (block.blocker_id = notification.user_id AND block.blocked_id = notification.actor_id)
                  OR
                  (block.blocker_id = notification.actor_id AND block.blocked_id = notification.user_id)
          )"#,
    )
    .bind(user_id)
    .bind(query.titles)
    .fetch_one(pool.get_ref())
    .await?;

    let mut rows = sqlx::query_as::<_, NotificationRow>(
        r#"SELECT notification.id, notification.kind,
            actor.id AS actor_id, actor.username AS actor_username,
            CASE
                WHEN actor.is_public OR visibility.status = 'accepted'
                THEN actor.avatar_url
                ELSE NULL
            END AS actor_avatar_url,
            media.tmdb_id, media.media_type, media.title, media.poster_path,
            notification.provider_name,
            notification.read_at, notification.created_at
        FROM notifications notification
        LEFT JOIN users actor ON actor.id = notification.actor_id
        LEFT JOIN media ON media.id = notification.media_id
        LEFT JOIN follows visibility
            ON visibility.follower_id = $1
            AND visibility.following_id = actor.id
            AND visibility.status = 'accepted'
        WHERE notification.user_id = $1
          AND ($5 OR notification.media_id IS NULL)
          AND NOT EXISTS (
              SELECT 1
              FROM user_blocks block
              WHERE
                  (block.blocker_id = notification.user_id AND block.blocked_id = notification.actor_id)
                  OR
                  (block.blocker_id = notification.actor_id AND block.blocked_id = notification.user_id)
          )
          AND (
            $2::timestamptz IS NULL
            OR (notification.created_at, notification.id) < ($2::timestamptz, $3::uuid)
          )
        ORDER BY notification.created_at DESC, notification.id DESC
        LIMIT $4"#,
    )
    .bind(user_id)
    .bind(before)
    .bind(before_id)
    .bind(limit + 1)
    .bind(query.titles)
    .fetch_all(pool.get_ref())
    .await?;

    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    Ok(HttpResponse::Ok().json(NotificationListResponse {
        items: rows
            .into_iter()
            .filter_map(NotificationRow::into_item)
            .collect(),
        unread_count,
        has_more,
    }))
}

async fn mark_read(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let notification_id = path.into_inner();
    let updated = sqlx::query_scalar::<_, Uuid>(
        "UPDATE notifications SET read_at = COALESCE(read_at, NOW())
         WHERE id = $1 AND user_id = $2 RETURNING id",
    )
    .bind(notification_id)
    .bind(user_id)
    .fetch_optional(pool.get_ref())
    .await?;

    if updated.is_none() {
        return Err(AppError::NotFound("Notification not found".to_string()));
    }
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Notification marked as read"})))
}

async fn mark_all_read(
    pool: web::Data<PgPool>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let updated = sqlx::query(
        "UPDATE notifications SET read_at = NOW()
         WHERE user_id = $1 AND read_at IS NULL",
    )
    .bind(user_id)
    .execute(pool.get_ref())
    .await?
    .rows_affected();

    Ok(HttpResponse::Ok().json(serde_json::json!({
        "message": "Notifications marked as read",
        "updated": updated,
    })))
}
