pub mod assets;
pub mod auth;
pub mod badges;
pub mod calendar;
pub mod cards;
pub mod client_errors;
pub mod csp_report;
pub mod encryption;
pub mod events;
pub mod health;
pub mod history;
pub mod hubs;
pub mod import;
pub mod lists;
pub mod media;
pub mod messages;
pub mod moderation;
pub mod new_episodes;
pub mod notifications;
pub mod push;
pub mod recap;
pub mod reports;
pub mod sitemaps;
pub mod stats;
pub mod title_pages;
pub mod tracking;
pub mod unfurl;
pub mod users;

use actix_web::web;

use crate::middleware::rate_limit::{RateLimit, RateLimitConfig};

/// The limiter every non-image API route shares. Env-driven via
/// `RATE_LIMIT_REQUESTS_PER_SECOND` / `RATE_LIMIT_BURST_SIZE`.
pub type SharedGovernorConfig = RateLimitConfig;

pub fn configure(cfg: &mut web::ServiceConfig) {
    // Same split as the rate-limited path, minus the limiters: public images
    // are top-level scopes registered before /api.
    assets::configure_public_images_unlimited(cfg);
    title_pages::configure(cfg);
    sitemaps::configure(cfg);

    cfg.service(
        web::scope("/api")
            .configure(health::configure)
            .configure(events::configure)
            .configure(encryption::configure)
            .configure(auth::configure)
            // assets before users: the exact /users/me/avatar resource must match
            // before the greedy /users scope claims the prefix.
            .configure(assets::configure)
            .configure(users::configure)
            .configure(notifications::configure)
            .configure(push::configure)
            .configure(reports::configure)
            .configure(badges::configure)
            .configure(calendar::configure)
            .configure(client_errors::configure)
            .configure(csp_report::configure)
            .configure(media::configure)
            .configure(messages::configure)
            .configure(moderation::configure)
            .configure(tracking::configure)
            .configure(history::configure)
            .configure(lists::configure)
            .configure(stats::configure)
            .configure(recap::configure)
            .configure(import::configure),
    );
}

pub fn configure_with_rate_limits(
    cfg: &mut web::ServiceConfig,
    auth_rate_limiter: &auth::AuthGovernorConfig,
    client_error_rate_limiter: &client_errors::ClientErrorGovernorConfig,
    csp_report_rate_limiter: &csp_report::CspReportGovernorConfig,
    push_rate_limiter: &push::PushGovernorConfig,
    image_rate_limiter: &assets::ImageGovernorConfig,
    shared_rate_limiter: &SharedGovernorConfig,
) {
    // Public images first, on their own generous budget: a grid of cards asks
    // for dozens at once, and under the shared API limit that burst came back as
    // 429s — a poster that never loads. These are top-level `/api/img` and
    // `/api/assets` scopes, matched before the `/api` scope below.
    assets::configure_public_images(cfg, image_rate_limiter);

    // Top level, beside the images and not inside `/api`: these answer the
    // shared page URLs themselves, and the vhost sends preview crawlers
    // straight here. Registered in this function specifically — `configure`
    // above is not the one the server builds itself from, which is how the
    // first version of this shipped as a 404 nobody's tests could see.
    unfurl::configure_rate_limited(cfg, shared_rate_limiter);
    // The public title pages, under /ro and /en, on the same shared budget.
    title_pages::configure_rate_limited(cfg, shared_rate_limiter);
    sitemaps::configure_rate_limited(cfg, shared_rate_limiter);

    cfg.service(
        web::scope("/api")
            // The shared limiter now wraps only the non-image API, not every
            // request via the App, so images are not double-counted.
            .wrap(RateLimit::new(shared_rate_limiter))
            .configure(health::configure)
            .configure(events::configure)
            .configure(encryption::configure)
            .configure(|cfg| auth::configure_rate_limited(cfg, auth_rate_limiter))
            .configure(assets::configure)
            .configure(users::configure)
            .configure(notifications::configure)
            .configure(|cfg| push::configure_rate_limited(cfg, push_rate_limiter))
            .configure(reports::configure)
            .configure(badges::configure)
            .configure(calendar::configure)
            .configure(|cfg| client_errors::configure_rate_limited(cfg, client_error_rate_limiter))
            .configure(|cfg| csp_report::configure_rate_limited(cfg, csp_report_rate_limiter))
            .configure(media::configure)
            .configure(messages::configure)
            .configure(moderation::configure)
            .configure(tracking::configure)
            .configure(history::configure)
            .configure(lists::configure)
            .configure(stats::configure)
            .configure(recap::configure)
            .configure(import::configure),
    );
}

#[cfg(test)]
mod tests {
    /// The module names configured inside the `/api` scope of `function`, in
    /// order, read from this file's own source.
    fn api_modules(function: &str) -> Vec<String> {
        let source = include_str!("mod.rs");
        let start = source
            .find(&format!("pub fn {function}("))
            .unwrap_or_else(|| panic!("{function} not found"));
        let body = &source[start..];
        let body = &body[..body.find("\n}\n").expect("function end")];
        let scope = &body[body.find("web::scope(\"/api\")").expect("/api scope")..];
        scope
            .split(".configure(")
            .skip(1)
            .map(|call| {
                // `users::configure` or `|cfg| auth::configure_rate_limited(...)`
                let call = call.trim_start_matches("|cfg| ");
                call[..call.find("::").expect("module path")].to_string()
            })
            .collect()
    }

    /// Integration tests build the app from `configure`; production builds it
    /// from `configure_with_rate_limits`. A module added to one and not the
    /// other passes every test and answers 404 in production, which is how the
    /// unfurl routes first shipped. The two lists must be the same.
    #[test]
    fn tests_and_production_mount_the_same_api_modules() {
        let tested = api_modules("configure");
        let served = api_modules("configure_with_rate_limits");
        assert!(tested.len() > 15, "parsed too few modules: {tested:?}");
        assert_eq!(tested, served);
    }
}
