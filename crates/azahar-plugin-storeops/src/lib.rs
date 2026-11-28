//! Store operations: COD confirmation, returns, promotions, reviews, customer
//! account extras, notifications, webhooks, analytics, search and courier
//! labels.

#![forbid(unsafe_code)]

pub mod accounts;
pub mod analytics;
pub mod cod;
pub mod courier;
pub mod helpers;
pub mod notifications;
pub mod promotions;
pub mod returns;
pub mod reviews;
pub mod search;
pub mod webhooks;
pub mod worker;

pub use worker::run;

use axum::Router;
use azahar_httpapi::AppState;
use azahar_plugins::{Manifest, Migration, Plugin as PluginTrait};

pub const PLUGIN_ID: &str = "storeops";

pub struct Plugin;

impl PluginTrait for Plugin {
    fn manifest(&self) -> Manifest {
        manifest()
    }

    fn migrations(&self) -> Vec<Migration> {
        migrations()
    }
}

#[must_use]
pub fn new() -> Plugin {
    Plugin
}

#[must_use]
pub fn manifest() -> Manifest {
    Manifest {
        id: PLUGIN_ID.to_string(),
        name: "Store operations".to_string(),
        version: "1.0.0".to_string(),
        description: "COD confirmation, returns, promotions, reviews, notifications, webhooks, analytics and courier labels.".to_string(),
        admin_path: "/admin/plugins/storeops/operations".to_string(),
        ..Manifest::default()
    }
}

#[must_use]
pub fn migrations() -> Vec<Migration> {
    vec![
        Migration {
            version: "001_storeops".to_string(),
            sql: include_str!("../migrations/001_storeops.sql").to_string(),
        },
        Migration {
            version: "002_storeops_templates".to_string(),
            sql: include_str!("../migrations/002_storeops_templates.sql").to_string(),
        },
        Migration {
            version: "003_storeops_webhook_retry".to_string(),
            sql: include_str!("../migrations/003_storeops_webhook_retry.sql").to_string(),
        },
    ]
}

pub fn storeops_routes() -> Router<AppState> {
    Router::new()
        .merge(cod::routes())
        .merge(returns::routes())
        .merge(promotions::routes())
        .merge(reviews::routes())
        .merge(accounts::routes())
        .merge(notifications::routes())
        .merge(webhooks::routes())
        .merge(analytics::routes())
        .merge(search::routes())
        .merge(courier::routes())
}
