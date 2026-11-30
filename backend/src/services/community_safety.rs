use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::errors::AppError;

pub const MAX_REPORTS_PER_24_HOURS: i64 = 20;
pub const MAX_BLOCKS_PER_USER: i64 = 5_000;

/// How an account that has blocked the viewer is named to them.
///
/// Blocking keeps the shared message history on both sides: the person blocked
/// may be the one who was harassed, and needs it to report. What it must not
/// keep handing out is the blocker's *current* identity. Somebody who blocks an
/// abuser and then renames their account to get away was still findable by
/// their new username from the old conversation, the export and — by blocking
/// back — the block list.
///
/// So wherever the viewer is shown an account that has blocked them, it is
/// named by this handle instead: `~` and the account id. `~` is not allowed in
/// usernames, so the handle can never collide with one, and the routes that
/// take a username accept it in its place. Older app builds that do not know
/// about it show the handle as text and still open the right thread.
pub fn hidden_handle(user_id: Uuid) -> String {
    format!("~{user_id}")
}

/// The account id a [`hidden_handle`] names, or `None` for a username.
pub fn parse_hidden_handle(value: &str) -> Option<Uuid> {
    value
        .strip_prefix('~')
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// Whether `blocker_id` has blocked `viewer_id` — the one direction in which
/// the viewer is not told who the other account is.
pub async fn has_blocked(
    pool: &PgPool,
    blocker_id: Uuid,
    viewer_id: Uuid,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2)",
    )
    .bind(blocker_id)
    .bind(viewer_id)
    .fetch_one(pool)
    .await?)
}

pub async fn interaction_is_blocked(
    pool: &PgPool,
    first_user_id: Uuid,
    second_user_id: Uuid,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(
            SELECT 1
            FROM user_blocks block
            WHERE
                (block.blocker_id = $1 AND block.blocked_id = $2)
                OR
                (block.blocker_id = $2 AND block.blocked_id = $1)
        )"#,
    )
    .bind(first_user_id)
    .bind(second_user_id)
    .fetch_one(pool)
    .await?)
}

pub async fn interaction_is_blocked_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    first_user_id: Uuid,
    second_user_id: Uuid,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(
            SELECT 1
            FROM user_blocks block
            WHERE
                (block.blocker_id = $1 AND block.blocked_id = $2)
                OR
                (block.blocker_id = $2 AND block.blocked_id = $1)
        )"#,
    )
    .bind(first_user_id)
    .bind(second_user_id)
    .fetch_one(&mut **tx)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_handle_names_the_account_and_reads_back() {
        let id = Uuid::new_v4();
        let handle = hidden_handle(id);
        assert!(handle.starts_with('~'));
        assert_eq!(parse_hidden_handle(&handle), Some(id));
    }

    #[test]
    fn a_username_is_never_read_as_a_hidden_handle() {
        // Usernames are letters, digits, `_` and `-`, so even one shaped like
        // an id is not a handle.
        let id = Uuid::new_v4();
        assert_eq!(parse_hidden_handle(&id.to_string()), None);
        assert_eq!(parse_hidden_handle("alice"), None);
        assert_eq!(parse_hidden_handle("~alice"), None);
        assert_eq!(parse_hidden_handle("~"), None);
        assert!(crate::dto::validation::validate_username(&hidden_handle(id)).is_err());
    }
}
