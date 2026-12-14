use actix_web::{
    cookie_0_18::{time::Duration as CookieDuration, Cookie, SameSite},
    http::header,
    web, HttpRequest, HttpResponse, HttpResponseBuilder,
};
use sqlx::PgPool;
use validator::Validate;

use crate::config::Config;
use crate::dto::auth::*;
use crate::errors::AppError;
use crate::middleware::auth::require_auth;
use crate::middleware::rate_limit::{client_ip, RateLimit, RateLimitConfig};
use crate::services;
use crate::services::email::EmailService;
use crate::services::password_breach::BreachChecker;
use crate::utils::password;

const REFRESH_COOKIE_NAME: &str = "cinetrack_refresh";
const REFRESH_COOKIE_PATH: &str = "/api/auth";

pub type AuthGovernorConfig = RateLimitConfig;

pub fn build_rate_limiter() -> AuthGovernorConfig {
    RateLimitConfig::new(3, 10).expect("Failed to build auth rate limiter")
}

fn scope() -> actix_web::Scope {
    web::scope("/auth")
        .route("/register", web::post().to(register))
        .route("/login", web::post().to(login))
        .route("/logout", web::post().to(logout))
        .route("/refresh", web::post().to(refresh))
        .route("/mobile/register", web::post().to(mobile_register))
        .route("/mobile/login", web::post().to(mobile_login))
        .route("/mobile/logout", web::post().to(mobile_logout))
        .route("/mobile/refresh", web::post().to(mobile_refresh))
        .route("/mobile/sessions", web::post().to(list_mobile_sessions))
        .route("/password", web::patch().to(change_password))
        .route("/password/forgot", web::post().to(forgot_password))
        .route("/password/reset", web::post().to(reset_password))
        .route("/email/verify", web::post().to(verify_email))
        .route("/email/resend", web::post().to(resend_email_verification))
        .route("/email/change", web::post().to(request_email_change))
        .route(
            "/email/change/confirm",
            web::post().to(confirm_email_change),
        )
        .route("/2fa/setup", web::post().to(setup_two_factor))
        .route("/2fa/enable", web::post().to(enable_two_factor))
        .route("/2fa/disable", web::post().to(disable_two_factor))
        .route("/sessions", web::get().to(list_sessions))
        .route("/security-activity", web::get().to(list_security_activity))
        .route("/sessions/logout-all", web::post().to(logout_all_sessions))
        .route("/sessions/{id}", web::delete().to(revoke_session))
        .route("/terms", web::post().to(accept_terms))
        .route("/me", web::get().to(me))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(scope());
}

pub fn configure_rate_limited(cfg: &mut web::ServiceConfig, rate_limiter: &AuthGovernorConfig) {
    cfg.service(scope().wrap(RateLimit::new(rate_limiter)));
}

async fn register(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    breach: web::Data<BreachChecker>,
    req: HttpRequest,
    body: web::Json<RegisterRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    breach.ensure_not_breached(&body.password).await?;
    let client = client_info(&req);
    let (resp, refresh_token, persistent) = services::auth::register(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        &client,
        body.into_inner(),
    )
    .await?;
    Ok(HttpResponse::Created()
        .cookie_0_18(refresh_cookie(&refresh_token, config.get_ref(), persistent))
        .json(resp))
}

async fn login(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
    body: web::Json<LoginRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    let client = client_info(&req);
    let (resp, refresh_token, persistent) = services::auth::login(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        &client,
        body.into_inner(),
    )
    .await?;
    Ok(HttpResponse::Ok()
        .cookie_0_18(refresh_cookie(&refresh_token, config.get_ref(), persistent))
        .json(resp))
}

async fn mobile_register(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    breach: web::Data<BreachChecker>,
    req: HttpRequest,
    body: web::Json<RegisterRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    breach.ensure_not_breached(&body.password).await?;
    let client = client_info(&req);
    // Mobile stores the refresh token itself and decides persistence on the
    // device, so the persistent flag the service returns is not needed here.
    let (resp, refresh_token, _persistent) = services::auth::register(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        &client,
        body.into_inner(),
    )
    .await?;
    Ok(no_store(HttpResponse::Created()).json(MobileAuthResponse::new(resp, refresh_token)))
}

async fn mobile_login(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
    body: web::Json<LoginRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    let client = client_info(&req);
    let (resp, refresh_token, _persistent) = services::auth::login(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        &client,
        body.into_inner(),
    )
    .await?;
    Ok(no_store(HttpResponse::Ok()).json(MobileAuthResponse::new(resp, refresh_token)))
}

async fn mobile_logout(
    pool: web::Data<PgPool>,
    body: web::Json<LogoutRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    services::auth::logout(pool.get_ref(), &body.refresh_token).await?;
    Ok(
        no_store(HttpResponse::Ok())
            .json(serde_json::json!({"message": "Logged out successfully"})),
    )
}

async fn mobile_refresh(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    body: web::Json<RefreshRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let client = client_info(&req);
    let (resp, refresh_token, _persistent) = services::auth::refresh_token(
        pool.get_ref(),
        config.get_ref(),
        &client,
        &body.refresh_token,
    )
    .await?;
    Ok(no_store(HttpResponse::Ok()).json(MobileAuthResponse::new(resp, refresh_token)))
}

async fn list_mobile_sessions(
    pool: web::Data<PgPool>,
    body: web::Json<RefreshRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let sessions =
        services::auth::list_sessions_for_refresh_token(pool.get_ref(), &body.refresh_token)
            .await?;
    Ok(no_store(HttpResponse::Ok()).json(sessions))
}

async fn logout(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    body: Option<web::Json<LogoutRequest>>,
) -> Result<HttpResponse, AppError> {
    enforce_cookie_origin(&req, config.get_ref())?;

    if let Some(refresh_token) = refresh_token_from_request(&req, body.as_deref()) {
        services::auth::logout(pool.get_ref(), &refresh_token).await?;
    }

    Ok(HttpResponse::Ok()
        .cookie_0_18(clear_refresh_cookie(config.get_ref()))
        .json(serde_json::json!({"message": "Logged out successfully"})))
}

fn no_store(mut response: HttpResponseBuilder) -> HttpResponseBuilder {
    response
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .insert_header((header::PRAGMA, "no-cache"));
    response
}

async fn refresh(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    body: Option<web::Json<RefreshRequest>>,
) -> Result<HttpResponse, AppError> {
    enforce_cookie_origin(&req, config.get_ref())?;

    let refresh_token = refresh_token_from_request(&req, body.as_deref())
        .ok_or_else(|| AppError::Unauthorized("Missing refresh token".to_string()))?;
    let client = client_info(&req);
    let (resp, new_refresh_token, persistent) =
        services::auth::refresh_token(pool.get_ref(), config.get_ref(), &client, &refresh_token)
            .await?;
    Ok(HttpResponse::Ok()
        .cookie_0_18(refresh_cookie(
            &new_refresh_token,
            config.get_ref(),
            persistent,
        ))
        .json(resp))
}

async fn me(pool: web::Data<PgPool>, req: HttpRequest) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let user = services::auth::get_current_user(pool.get_ref(), user_id).await?;
    Ok(HttpResponse::Ok().json(user))
}

async fn accept_terms(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    body: web::Json<AcceptTermsRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    if !body.accepted_terms {
        return Err(AppError::BadRequest(
            "Terms acceptance must be explicit".to_string(),
        ));
    }

    let user = services::legal::accept_current_terms(pool.get_ref(), user_id).await?;
    Ok(HttpResponse::Ok().json(UserResponse::from(user)))
}

async fn change_password(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    breach: web::Data<BreachChecker>,
    req: HttpRequest,
    body: web::Json<ChangePasswordRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    // Every route that runs Argon2 takes a place in the per-address share, not
    // only sign-in: the four workers are shared by everyone, and a signed-in
    // account repeating its own correct password was otherwise uncapped.
    let _place = password::claim_password_request(client_ip(&req))?;
    breach.ensure_not_breached(&body.new_password).await?;
    let client = client_info(&req);
    let security = services::auth::SecurityContext {
        email_service: email_service.get_ref(),
        client: &client,
    };
    let data = body.into_inner();
    services::auth::change_password(pool.get_ref(), config.get_ref(), &security, user_id, &data)
        .await?;

    // All refresh tokens were revoked; drop the current session's cookie too.
    Ok(HttpResponse::Ok()
        .cookie_0_18(clear_refresh_cookie(config.get_ref()))
        .json(serde_json::json!({"message": "Password changed successfully"})))
}

async fn forgot_password(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    body: web::Json<ForgotPasswordRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    services::auth::forgot_password(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        &body.email,
    )
    .await?;

    // Always the same response, regardless of whether the email exists.
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "message": "If that email is registered, a reset link has been sent"
    })))
}

async fn reset_password(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    breach: web::Data<BreachChecker>,
    req: HttpRequest,
    body: web::Json<ResetPasswordRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    // The link first, then the password. Checking the password against the
    // breach corpus is an outbound request, and it used to run for any token at
    // all, so anyone could make the server call out without holding a link.
    services::auth::ensure_reset_token_usable(pool.get_ref(), &body.token).await?;
    breach.ensure_not_breached(&body.new_password).await?;
    let client = client_info(&req);
    let security = services::auth::SecurityContext {
        email_service: email_service.get_ref(),
        client: &client,
    };
    let data = body.into_inner();
    services::auth::reset_password(pool.get_ref(), &security, &data.token, &data.new_password)
        .await?;

    Ok(HttpResponse::Ok()
        .cookie_0_18(clear_refresh_cookie(config.get_ref()))
        .json(serde_json::json!({"message": "Password reset successfully"})))
}

async fn verify_email(
    pool: web::Data<PgPool>,
    body: web::Json<VerifyEmailRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    services::auth::verify_email(pool.get_ref(), &body.token).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Email verified successfully"})))
}

async fn request_email_change(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
    body: web::Json<ChangeEmailRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    let client = client_info(&req);
    let security = services::auth::SecurityContext {
        email_service: email_service.get_ref(),
        client: &client,
    };
    let data = body.into_inner();
    services::auth::request_email_change(
        pool.get_ref(),
        config.get_ref(),
        &security,
        user_id,
        &data.current_password,
        &data.new_email,
        data.totp_code.as_deref(),
    )
    .await?;

    Ok(HttpResponse::Ok().json(serde_json::json!({
        "message": "Check the new address for a confirmation link"
    })))
}

async fn confirm_email_change(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    body: web::Json<ConfirmEmailChangeRequest>,
) -> Result<HttpResponse, AppError> {
    body.validate()?;
    let client = client_info(&req);
    services::auth::confirm_email_change(pool.get_ref(), &client, &body.token).await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Email address updated"})))
}

async fn resend_email_verification(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    services::auth::resend_email_verification(
        pool.get_ref(),
        config.get_ref(),
        email_service.get_ref(),
        user_id,
    )
    .await?;
    // Uniform response whether or not a new link was actually sent.
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "message": "If your email needs confirming, a new link has been sent"
    })))
}

async fn setup_two_factor(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    body: web::Json<SetupTwoFactorRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    let setup =
        services::auth::setup_two_factor(pool.get_ref(), config.get_ref(), user_id, &body.password)
            .await?;
    Ok(no_store(HttpResponse::Ok()).json(setup))
}

async fn enable_two_factor(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
    body: web::Json<EnableTwoFactorRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    let client = client_info(&req);
    let security = services::auth::SecurityContext {
        email_service: email_service.get_ref(),
        client: &client,
    };
    let recovery_codes = services::auth::enable_two_factor(
        pool.get_ref(),
        config.get_ref(),
        &security,
        user_id,
        body.code.trim(),
    )
    .await?;
    Ok(no_store(HttpResponse::Ok()).json(TwoFactorEnabledResponse { recovery_codes }))
}

async fn disable_two_factor(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    email_service: web::Data<EmailService>,
    req: HttpRequest,
    body: web::Json<DisableTwoFactorRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    body.validate()?;
    let _place = password::claim_password_request(client_ip(&req))?;
    let client = client_info(&req);
    let security = services::auth::SecurityContext {
        email_service: email_service.get_ref(),
        client: &client,
    };
    services::auth::disable_two_factor(
        pool.get_ref(),
        config.get_ref(),
        &security,
        user_id,
        &body.password,
        body.totp_code.as_deref(),
    )
    .await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Two-factor disabled"})))
}

async fn list_sessions(
    pool: web::Data<PgPool>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let current = req
        .cookie_0_18(REFRESH_COOKIE_NAME)
        .map(|cookie| cookie.value().to_owned())
        .filter(|token| !token.is_empty());
    let sessions =
        services::auth::list_sessions(pool.get_ref(), user_id, current.as_deref()).await?;
    Ok(no_store(HttpResponse::Ok()).json(sessions))
}

async fn list_security_activity(
    pool: web::Data<PgPool>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let activity = services::security_activity::list_for_user(pool.get_ref(), user_id).await?;
    Ok(no_store(HttpResponse::Ok()).json(activity))
}

async fn revoke_session(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    path: web::Path<uuid::Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let client = client_info(&req);
    services::auth::revoke_session(
        pool.get_ref(),
        config.get_ref(),
        &client,
        user_id,
        path.into_inner(),
    )
    .await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"message": "Session revoked"})))
}

async fn logout_all_sessions(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let client = client_info(&req);
    services::auth::logout_all_sessions(pool.get_ref(), &client, user_id).await?;
    Ok(HttpResponse::Ok()
        .cookie_0_18(clear_refresh_cookie(config.get_ref()))
        .json(serde_json::json!({"message": "Signed out of all sessions"})))
}

/// Collect best-effort client metadata (User-Agent, real IP) for session
/// tracking. User-Agent is bounded to the column width.
pub(crate) fn client_info(req: &HttpRequest) -> services::auth::ClientInfo {
    let user_agent = req
        .headers()
        .get(actix_web::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .chars()
                .map(|character| {
                    if character.is_control() {
                        ' '
                    } else {
                        character
                    }
                })
                .take(512)
                .collect::<String>()
        });
    let ip_address = crate::middleware::rate_limit::client_ip(req).map(|ip| ip.to_string());

    services::auth::ClientInfo {
        user_agent,
        ip_address,
    }
}

fn refresh_token_from_request<T>(req: &HttpRequest, body: Option<&T>) -> Option<String>
where
    T: RefreshTokenPayload,
{
    req.cookie_0_18(REFRESH_COOKIE_NAME)
        .map(|cookie| cookie.value().to_owned())
        .filter(|token| !token.is_empty())
        .or_else(|| body.map(|payload| payload.refresh_token().to_owned()))
}

fn enforce_cookie_origin(req: &HttpRequest, config: &Config) -> Result<(), AppError> {
    if req.cookie_0_18(REFRESH_COOKIE_NAME).is_none() {
        return Ok(());
    }

    let origin = req
        .headers()
        .get(actix_web::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim_end_matches('/'))
        .ok_or_else(|| AppError::Forbidden("Cookie request origin is required".to_string()))?;

    let allowed = config
        .cors_allowed_origins
        .iter()
        .any(|allowed| allowed.trim_end_matches('/') == origin);
    if !allowed {
        return Err(AppError::Forbidden(
            "Cross-origin cookie request denied".to_string(),
        ));
    }

    Ok(())
}

trait RefreshTokenPayload {
    fn refresh_token(&self) -> &str;
}

impl RefreshTokenPayload for RefreshRequest {
    fn refresh_token(&self) -> &str {
        &self.refresh_token
    }
}

impl RefreshTokenPayload for LogoutRequest {
    fn refresh_token(&self) -> &str {
        &self.refresh_token
    }
}

fn refresh_cookie(token: &str, config: &Config, persistent: bool) -> Cookie<'static> {
    let mut builder = Cookie::build((REFRESH_COOKIE_NAME, token.to_string()))
        .http_only(true)
        .secure(config.is_production())
        .same_site(SameSite::Strict)
        .path(REFRESH_COOKIE_PATH);
    // "Keep me logged in": a persistent cookie carries a Max-Age and survives
    // closing the browser; without it the cookie is session-scoped and the
    // browser drops it when the last tab closes, so the next visit signs in
    // fresh. The choice is recorded on the refresh-token row and travels through
    // rotations, so a session-scoped session stays session-scoped as it refreshes.
    if persistent {
        builder = builder.max_age(CookieDuration::days(config.jwt_refresh_expiry_days));
    }
    builder.build()
}

pub(crate) fn clear_refresh_cookie(config: &Config) -> Cookie<'static> {
    Cookie::build((REFRESH_COOKIE_NAME, ""))
        .http_only(true)
        .secure(config.is_production())
        .same_site(SameSite::Strict)
        .path(REFRESH_COOKIE_PATH)
        .max_age(CookieDuration::seconds(0))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test as actix_test, App};

    fn test_config(app_env: &str) -> Config {
        Config {
            app_env: app_env.to_string(),
            ..Config::for_test()
        }
    }

    #[test]
    fn refresh_cookie_uses_http_only_strict_and_auth_path() {
        let config = test_config("development");
        let cookie = refresh_cookie("refresh-token", &config, true);

        assert_eq!(cookie.name(), REFRESH_COOKIE_NAME);
        assert_eq!(cookie.value(), "refresh-token");
        assert_eq!(cookie.path(), Some(REFRESH_COOKIE_PATH));
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.secure(), Some(false));
        assert_eq!(cookie.same_site(), Some(SameSite::Strict));
    }

    #[test]
    fn refresh_cookie_is_secure_in_production() {
        let config = test_config("production");
        let cookie = refresh_cookie("refresh-token", &config, true);

        assert_eq!(cookie.secure(), Some(true));
    }

    #[test]
    fn persistent_refresh_cookie_carries_a_max_age() {
        // "Keep me logged in": the cookie survives closing the browser.
        let config = test_config("development");
        let cookie = refresh_cookie("refresh-token", &config, true);
        assert_eq!(
            cookie.max_age(),
            Some(CookieDuration::days(config.jwt_refresh_expiry_days))
        );
    }

    #[test]
    fn session_scoped_refresh_cookie_has_no_max_age() {
        // Without "keep me logged in" the cookie is session-scoped: no Max-Age, so
        // the browser drops it when the last tab closes and the next visit signs
        // in fresh. Same security attributes otherwise.
        let config = test_config("development");
        let cookie = refresh_cookie("refresh-token", &config, false);
        assert_eq!(cookie.max_age(), None);
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.same_site(), Some(SameSite::Strict));
        assert_eq!(cookie.path(), Some(REFRESH_COOKIE_PATH));
    }

    #[test]
    fn clear_refresh_cookie_expires_cookie() {
        let config = test_config("development");
        let cookie = clear_refresh_cookie(&config);

        assert_eq!(cookie.name(), REFRESH_COOKIE_NAME);
        assert_eq!(cookie.value(), "");
        assert_eq!(cookie.path(), Some(REFRESH_COOKIE_PATH));
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.max_age(), Some(CookieDuration::seconds(0)));
    }

    #[test]
    fn cookie_request_accepts_configured_origin() {
        let config = test_config("production");
        let req = actix_web::test::TestRequest::default()
            .cookie_0_18(Cookie::new(REFRESH_COOKIE_NAME, "token"))
            .insert_header(("Origin", "http://localhost:5173"))
            .to_http_request();

        assert!(enforce_cookie_origin(&req, &config).is_ok());
    }

    #[test]
    fn cookie_request_rejects_missing_or_cross_site_origin() {
        let config = test_config("production");
        let missing = actix_web::test::TestRequest::default()
            .cookie_0_18(Cookie::new(REFRESH_COOKIE_NAME, "token"))
            .to_http_request();
        let cross_site = actix_web::test::TestRequest::default()
            .cookie_0_18(Cookie::new(REFRESH_COOKIE_NAME, "token"))
            .insert_header(("Origin", "https://attacker.example"))
            .to_http_request();

        assert!(matches!(
            enforce_cookie_origin(&missing, &config),
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            enforce_cookie_origin(&cross_site, &config),
            Err(AppError::Forbidden(_))
        ));
    }

    #[test]
    fn non_cookie_client_does_not_require_origin() {
        let config = test_config("production");
        let req = actix_web::test::TestRequest::default().to_http_request();

        assert!(enforce_cookie_origin(&req, &config).is_ok());
    }

    /// The limiter and the key extractor are each tested on their own; this
    /// composes them, because the property that matters is emergent. Behind the
    /// proxy every request arrives from the same peer, so if the forwarded
    /// address were ignored the whole user base would share one bucket, and one
    /// noisy client would lock everyone out.
    #[actix_web::test]
    async fn auth_rate_limiter_buckets_per_forwarded_client() {
        async fn ok() -> HttpResponse {
            HttpResponse::Ok().finish()
        }

        let limiter = build_rate_limiter();
        let app = actix_test::init_service(
            App::new()
                .wrap(RateLimit::new(&limiter))
                .route("/", web::get().to(ok)),
        )
        .await;
        // A trusted proxy: loopback, exactly what nginx looks like to us.
        let peer: std::net::SocketAddr = "127.0.0.1:4321".parse().unwrap();

        let call = |client: &'static str| {
            actix_test::TestRequest::get()
                .uri("/")
                .peer_addr(peer)
                .insert_header(("x-forwarded-for", client))
                .to_request()
        };

        // Exhaust one client's burst.
        for _ in 0..10 {
            let response = actix_test::call_service(&app, call("203.0.113.10")).await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let response = actix_test::call_service(&app, call("203.0.113.10")).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);

        // A different forwarded client must be unaffected by that exhaustion.
        let response = actix_test::call_service(&app, call("203.0.113.11")).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "one client's burst must not throttle another"
        );
    }

    #[actix_web::test]
    async fn auth_rate_limiter_is_shared_between_app_workers() {
        async fn ok() -> HttpResponse {
            HttpResponse::Ok().finish()
        }

        let limiter = build_rate_limiter();
        let app_one = actix_test::init_service(
            App::new()
                .wrap(RateLimit::new(&limiter))
                .route("/", web::get().to(ok)),
        )
        .await;
        let app_two = actix_test::init_service(
            App::new()
                .wrap(RateLimit::new(&limiter))
                .route("/", web::get().to(ok)),
        )
        .await;
        let peer = "198.51.100.10:4321".parse().unwrap();

        for index in 0..10 {
            let request = actix_test::TestRequest::get()
                .uri("/")
                .peer_addr(peer)
                .to_request();
            let response = if index % 2 == 0 {
                actix_test::call_service(&app_one, request).await
            } else {
                actix_test::call_service(&app_two, request).await
            };
            assert_eq!(response.status(), StatusCode::OK);
        }

        let request = actix_test::TestRequest::get()
            .uri("/")
            .peer_addr(peer)
            .to_request();
        let response = actix_test::call_service(&app_two, request).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
