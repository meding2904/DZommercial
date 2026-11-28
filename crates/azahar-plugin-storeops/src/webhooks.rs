//! Webhook endpoints, signed deliveries and API keys.
//!
//! Deliveries are queued in the outbox and signed with the endpoint secret at
//! dispatch time. API keys are stored as SHA-256 hashes and the plaintext token
//! is only returned by the create call.

use std::collections::HashMap;
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use azahar_auth::{hash_token, new_token};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::JsonBody;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{Store, StoreError};
use hmac::{Hmac, Mac};
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::helpers::{admin_user, ensure_plugin, now_iso};
use crate::notifications;

pub const WEBHOOKS_PATH: &str = "/api/plugins/storeops/admin/webhooks";
pub const WEBHOOK_ID_PATH: &str = "/api/plugins/storeops/admin/webhooks/{id}";
pub const WEBHOOK_TEST_PATH: &str = "/api/plugins/storeops/admin/webhooks/{id}/test";
pub const WEBHOOK_DISPATCH_PATH: &str = "/api/plugins/storeops/admin/webhooks/dispatch";
pub const API_KEYS_PATH: &str = "/api/plugins/storeops/admin/api-keys";
pub const API_KEY_ID_PATH: &str = "/api/plugins/storeops/admin/api-keys/{id}";
pub const API_KEY_WHOAMI_PATH: &str = "/api/plugins/storeops/api/whoami";

const DISPATCH_LIMIT: i64 = 20;
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ERROR_CHARS: usize = 500;
const SIGNATURE_HEADER: &str = "X-Azahar-Signature";
const EVENT_HEADER: &str = "X-Azahar-Event";

/// The worker and the admin dispatch route both drain the delivery queue. One
/// process-wide guard keeps them from picking up the same batch twice.
static DISPATCH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type HmacSha256 = Hmac<Sha256>;

/// One webhook endpoint. The secret is deliberately absent from this type: it
/// is returned once by `POST /webhooks` and never listed again.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Endpoint {
    pub id: String,
    pub url: String,
    pub events: Vec<String>,
    pub active: bool,
    pub created_at: String,
}

/// One queued webhook delivery.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Delivery {
    pub id: String,
    pub endpoint_id: String,
    pub event: String,
    pub payload: Value,
    pub status: String,
    pub attempts: i64,
    pub last_error: String,
    pub created_at: String,
    pub delivered_at: String,
}

/// One API key row. The hash never leaves this module.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub active: bool,
    pub created_at: String,
    pub last_used_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateEndpointRequest {
    url: String,
    events: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateApiKeyRequest {
    name: String,
    scopes: Vec<String>,
}

/// A pending delivery joined with the endpoint it belongs to.
struct PendingDelivery {
    id: String,
    endpoint_id: String,
    event: String,
    payload: String,
    attempts: i64,
    url: String,
    secret: String,
    active: i64,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(WEBHOOKS_PATH, get(list_endpoints).post(create_endpoint))
        .route(WEBHOOK_ID_PATH, delete(deactivate_endpoint))
        .route(WEBHOOK_TEST_PATH, post(test_endpoint))
        .route(WEBHOOK_DISPATCH_PATH, post(dispatch))
        .route(API_KEYS_PATH, get(list_api_keys).post(create_api_key))
        .route(API_KEY_ID_PATH, delete(deactivate_api_key))
        .route(API_KEY_WHOAMI_PATH, get(api_key_whoami))
}

async fn api_key_whoami(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiProblem> {
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| problem(401, "unauthorized", "Send an API key."))?;
    let key_hash = hash_api_key(token);
    let mut rows = state
        .store
        .conn()
        .query(
            "SELECT id, name, scopes FROM storeops_api_keys WHERE key_hash = ? AND active = 1",
            params![key_hash],
        )
        .await
        .map_err(|_| internal_error())?;
    let Some(row) = rows.next().await.map_err(|_| internal_error())? else {
        return Err(problem(401, "unauthorized", "The API key is not valid."));
    };
    let id: String = row.get(0).map_err(|_| internal_error())?;
    let name: String = row.get(1).map_err(|_| internal_error())?;
    let scopes: String = row.get(2).map_err(|_| internal_error())?;
    state
        .store
        .conn()
        .execute(
            "UPDATE storeops_api_keys SET last_used_at = ? WHERE id = ?",
            params![now_iso(), id],
        )
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(
        200,
        &json!({ "name": name, "scopes": serde_json::from_str::<Value>(&scopes).unwrap_or_else(|_| json!([])) }),
    ))
}

/// `sha256=<hex>` over the exact bytes that are posted.
#[must_use]
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts keys of any length");
    mac.update(body);
    format!("sha256={}", hex_string(&mac.finalize().into_bytes()))
}

fn hex_string(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Only absolute http and https URLs are accepted, so a webhook can never be a
/// `file:` or `javascript:` target.
#[must_use]
pub fn valid_http_url(raw: &str) -> bool {
    let raw = raw.trim();
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    !host.is_empty() && host != "."
}

/// The API key hash stored in the database.
#[must_use]
pub fn hash_api_key(token: &str) -> String {
    hash_token(token)
}

/// A fresh `azk_` token: 32 lowercase hex characters from a CSPRNG.
pub fn generate_api_key() -> Result<String, ApiProblem> {
    let random = new_token().map_err(|_| internal_error())?;
    let hash = hash_token(&random);
    Ok(format!("azk_{}", &hash[..32]))
}

fn endpoint_subscribed(events: &[String], event: &str) -> bool {
    events
        .iter()
        .any(|subscribed| subscribed == event || subscribed == "*")
}

fn decode_events(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn decode_scopes(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

async fn list_endpoints(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let endpoints = query_endpoints(state.store.conn())
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(200, &json!({ "items": endpoints })))
}

async fn create_endpoint(
    State(state): State<AppState>,
    session_user: SessionUser,
    JsonBody { payload: input, .. }: JsonBody<CreateEndpointRequest>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let mut fields = HashMap::new();
    let url = input.url.trim().to_string();
    if !valid_http_url(&url) {
        fields.insert("url".to_string(), "Enter an http or https URL.".to_string());
    }
    let mut events = Vec::new();
    for event in &input.events {
        let event = event.trim();
        if event.is_empty() {
            fields.insert(
                "events".to_string(),
                "Enter a non-empty event name.".to_string(),
            );
            continue;
        }
        if !events.iter().any(|known| known == event) {
            events.push(event.to_string());
        }
    }
    if events.is_empty() {
        fields.insert(
            "events".to_string(),
            "Choose at least one event, or \"*\".".to_string(),
        );
    }
    if !fields.is_empty() {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            fields,
        ));
    }

    let secret = new_token().map_err(|_| internal_error())?;
    let endpoint = Endpoint {
        id: new_id("whk"),
        url,
        events,
        active: true,
        created_at: now_iso(),
    };
    insert_endpoint(state.store.conn(), &endpoint, &secret)
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(
        201,
        &json!({
            "id": endpoint.id,
            "url": endpoint.url,
            "events": endpoint.events,
            "active": endpoint.active,
            "created_at": endpoint.created_at,
            "secret": secret,
        }),
    ))
}

async fn deactivate_endpoint(
    State(state): State<AppState>,
    session_user: SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let affected = state
        .store
        .conn()
        .execute(
            "UPDATE storeops_webhook_endpoints SET active = 0 WHERE id = ?",
            params![id],
        )
        .await
        .map_err(|_| internal_error())?;
    if affected == 0 {
        return Err(problem(404, "not_found", "Webhook not found."));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn test_endpoint(
    State(state): State<AppState>,
    session_user: SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let conn = state.store.conn();
    if query_endpoint(conn, &id)
        .await
        .map_err(|_| internal_error())?
        .is_none()
    {
        return Err(problem(404, "not_found", "Webhook not found."));
    }
    let delivery = insert_delivery(conn, &id, "test", &json!({ "test": true }))
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(202, &delivery))
}

async fn dispatch(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let (sent, failed, results) = dispatch_pending(&state.store).await?;
    Ok(json_response(
        200,
        &json!({ "sent": sent, "failed": failed, "results": results }),
    ))
}

pub async fn dispatch_pending(store: &Store) -> Result<(i64, i64, Vec<Value>), ApiProblem> {
    let _guard = DISPATCH_LOCK.lock().await;
    let conn = store.conn();
    let pending = pending_deliveries(conn)
        .await
        .map_err(|_| internal_error())?;
    let client = reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .build()
        .map_err(|_| internal_error())?;

    let mut sent = 0_i64;
    let mut failed = 0_i64;
    let mut results = Vec::with_capacity(pending.len());
    for pending in pending {
        let signature = sign(&pending.secret, pending.payload.as_bytes());
        let outcome = if pending.active == 0 {
            Err("Endpoint is inactive.".to_string())
        } else {
            let response = client
                .post(&pending.url)
                .header(SIGNATURE_HEADER, signature)
                .header(EVENT_HEADER, pending.event.as_str())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(pending.payload)
                .send()
                .await;
            match response {
                Ok(response) if response.status().is_success() => Ok(()),
                Ok(response) => Err(response_error("Webhook", response).await),
                Err(error) => Err(format!("Webhook request failed: {error}")),
            }
        };

        let attempts = pending.attempts + 1;
        let (status, error, delivered_at, next_attempt_at) = match outcome {
            Ok(()) => {
                sent += 1;
                ("sent", String::new(), now_iso(), String::new())
            }
            Err(error) => {
                failed += 1;
                let error = truncate(&error, MAX_ERROR_CHARS);
                match retry_schedule(attempts) {
                    Some(next) => ("pending", error, String::new(), next),
                    None => ("failed", error, String::new(), String::new()),
                }
            }
        };
        finish_delivery(
            conn,
            &pending.id,
            attempts,
            status,
            &error,
            &delivered_at,
            &next_attempt_at,
        )
        .await
        .map_err(|_| internal_error())?;
        results.push(json!({
            "id": pending.id,
            "endpoint_id": pending.endpoint_id,
            "event": pending.event,
            "status": status,
            "error": error,
        }));
    }

    Ok((sent, failed, results))
}

/// Queues one delivery for every active endpoint subscribed to `event` or to
/// the `"*"` wildcard.
pub async fn emit(store: &Store, event: &str, payload: &Value) -> Result<usize, ApiProblem> {
    let event = event.trim();
    if event.is_empty() {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([("event".to_string(), "Choose an event.".to_string())]),
        ));
    }
    let conn = store.conn();
    let endpoints = query_active_endpoints(conn)
        .await
        .map_err(|_| internal_error())?;
    let mut queued = 0;
    for endpoint in endpoints {
        if !endpoint_subscribed(&endpoint.events, event) {
            continue;
        }
        insert_delivery(conn, &endpoint.id, event, payload)
            .await
            .map_err(|_| internal_error())?;
        queued += 1;
    }
    Ok(queued)
}

async fn list_api_keys(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let keys = query_api_keys(state.store.conn())
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(200, &json!({ "items": keys })))
}

async fn create_api_key(
    State(state): State<AppState>,
    session_user: SessionUser,
    JsonBody { payload: input, .. }: JsonBody<CreateApiKeyRequest>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let mut fields = HashMap::new();
    let name = input.name.trim().to_string();
    if name.is_empty() {
        fields.insert("name".to_string(), "Enter a name.".to_string());
    }
    let mut scopes = Vec::new();
    for scope in &input.scopes {
        let scope = scope.trim();
        if scope.is_empty() {
            fields.insert(
                "scopes".to_string(),
                "Enter a non-empty scope name.".to_string(),
            );
            continue;
        }
        if !scopes.iter().any(|known| known == scope) {
            scopes.push(scope.to_string());
        }
    }
    if !fields.is_empty() {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            fields,
        ));
    }

    let token = generate_api_key()?;
    let key = ApiKey {
        id: new_id("key"),
        name,
        scopes,
        active: true,
        created_at: now_iso(),
        last_used_at: String::new(),
    };
    let key_hash = hash_api_key(&token);
    state
        .store
        .conn()
        .execute(
            "INSERT INTO storeops_api_keys
             (id, name, key_hash, scopes, active, created_at, last_used_at)
             VALUES (?, ?, ?, ?, 1, ?, '')",
            params![
                key.id.clone(),
                key.name.clone(),
                key_hash,
                serde_json::to_string(&key.scopes).unwrap_or_else(|_| "[]".to_string()),
                key.created_at.clone()
            ],
        )
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(
        201,
        &json!({
            "id": key.id,
            "name": key.name,
            "scopes": key.scopes,
            "active": key.active,
            "created_at": key.created_at,
            "last_used_at": key.last_used_at,
            "token": token,
        }),
    ))
}

async fn deactivate_api_key(
    State(state): State<AppState>,
    session_user: SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let affected = state
        .store
        .conn()
        .execute(
            "UPDATE storeops_api_keys SET active = 0 WHERE id = ?",
            params![id],
        )
        .await
        .map_err(|_| internal_error())?;
    if affected == 0 {
        return Err(problem(404, "not_found", "API key not found."));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn query_endpoints(conn: &Connection) -> Result<Vec<Endpoint>, StoreError> {
    query_endpoint_rows(
        conn,
        "SELECT id, url, events, active, created_at
         FROM storeops_webhook_endpoints
         ORDER BY created_at DESC, id DESC",
        None,
    )
    .await
}

async fn query_active_endpoints(conn: &Connection) -> Result<Vec<Endpoint>, StoreError> {
    query_endpoint_rows(
        conn,
        "SELECT id, url, events, active, created_at
         FROM storeops_webhook_endpoints
         WHERE active = 1
         ORDER BY created_at, id",
        None,
    )
    .await
}

async fn query_endpoint(conn: &Connection, id: &str) -> Result<Option<Endpoint>, StoreError> {
    let mut endpoints = query_endpoint_rows(
        conn,
        "SELECT id, url, events, active, created_at
         FROM storeops_webhook_endpoints
         WHERE id = ?",
        Some(id),
    )
    .await?;
    Ok(endpoints.pop())
}

async fn query_endpoint_rows(
    conn: &Connection,
    sql: &str,
    id: Option<&str>,
) -> Result<Vec<Endpoint>, StoreError> {
    let mut rows = match id {
        Some(id) => conn.query(sql, params![id]).await?,
        None => conn.query(sql, ()).await?,
    };
    let mut endpoints = Vec::new();
    while let Some(row) = rows.next().await? {
        endpoints.push(scan_endpoint(&row)?);
    }
    Ok(endpoints)
}

fn scan_endpoint(row: &Row) -> Result<Endpoint, StoreError> {
    let events: String = row.get(2)?;
    let active: i64 = row.get(3)?;
    Ok(Endpoint {
        id: row.get(0)?,
        url: row.get(1)?,
        events: decode_events(&events),
        active: active != 0,
        created_at: row.get(4)?,
    })
}

async fn insert_endpoint(
    conn: &Connection,
    endpoint: &Endpoint,
    secret: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO storeops_webhook_endpoints (id, url, secret, events, active, created_at)
         VALUES (?, ?, ?, ?, 1, ?)",
        params![
            endpoint.id.clone(),
            endpoint.url.clone(),
            secret,
            serde_json::to_string(&endpoint.events).unwrap_or_else(|_| "[]".to_string()),
            endpoint.created_at.clone()
        ],
    )
    .await?;
    Ok(())
}

async fn pending_deliveries(conn: &Connection) -> Result<Vec<PendingDelivery>, StoreError> {
    let mut rows = conn
        .query(
            "SELECT d.id, d.event, d.payload, d.attempts, e.url, e.secret, e.active, d.endpoint_id
             FROM storeops_webhook_deliveries d
             JOIN storeops_webhook_endpoints e ON e.id = d.endpoint_id
             WHERE d.status = 'pending'
               AND (d.next_attempt_at = '' OR d.next_attempt_at <= ?)
             ORDER BY d.created_at, d.id
             LIMIT ?",
            params![now_iso(), DISPATCH_LIMIT],
        )
        .await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        pending.push(PendingDelivery {
            id: row.get(0)?,
            event: row.get(1)?,
            payload: row.get(2)?,
            attempts: row.get(3)?,
            url: row.get(4)?,
            secret: row.get(5)?,
            active: row.get(6)?,
            endpoint_id: row.get(7)?,
        });
    }
    Ok(pending)
}

async fn insert_delivery(
    conn: &Connection,
    endpoint_id: &str,
    event: &str,
    payload: &Value,
) -> Result<Delivery, StoreError> {
    let delivery = Delivery {
        id: new_id("whd"),
        endpoint_id: endpoint_id.to_string(),
        event: event.to_string(),
        payload: payload.clone(),
        status: "pending".to_string(),
        attempts: 0,
        last_error: String::new(),
        created_at: now_iso(),
        delivered_at: String::new(),
    };
    conn.execute(
        "INSERT INTO storeops_webhook_deliveries
         (id, endpoint_id, event, payload, status, attempts, last_error, created_at, delivered_at)
         VALUES (?, ?, ?, ?, 'pending', 0, '', ?, '')",
        params![
            delivery.id.clone(),
            delivery.endpoint_id.clone(),
            delivery.event.clone(),
            delivery.payload.to_string(),
            delivery.created_at.clone()
        ],
    )
    .await?;
    Ok(delivery)
}

async fn finish_delivery(
    conn: &Connection,
    id: &str,
    attempts: i64,
    status: &str,
    error: &str,
    delivered_at: &str,
    next_attempt_at: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE storeops_webhook_deliveries
         SET status = ?, attempts = ?, last_error = ?, delivered_at = ?, next_attempt_at = ?
         WHERE id = ?",
        params![status, attempts, error, delivered_at, next_attempt_at, id],
    )
    .await?;
    Ok(())
}

/// The next attempt instant while the delivery has attempts left, or `None`
/// once the limit is reached and the delivery should be marked failed.
fn retry_schedule(attempts: i64) -> Option<String> {
    (attempts < notifications::MAX_ATTEMPTS).then(|| notifications::retry_at(attempts))
}

async fn query_api_keys(conn: &Connection) -> Result<Vec<ApiKey>, StoreError> {
    let mut rows = conn
        .query(
            "SELECT id, name, scopes, active, created_at, last_used_at
             FROM storeops_api_keys
             ORDER BY created_at DESC, id DESC",
            (),
        )
        .await?;
    let mut keys = Vec::new();
    while let Some(row) = rows.next().await? {
        let scopes: String = row.get(2)?;
        let active: i64 = row.get(3)?;
        keys.push(ApiKey {
            id: row.get(0)?,
            name: row.get(1)?,
            scopes: decode_scopes(&scopes),
            active: active != 0,
            created_at: row.get(4)?,
            last_used_at: row.get(5)?,
        });
    }
    Ok(keys)
}

async fn response_error(provider: &str, response: reqwest::Response) -> String {
    let status = response.status();
    let detail = response.text().await.unwrap_or_default();
    let detail = truncate(detail.trim(), 300);
    if detail.is_empty() {
        format!("{provider} returned {status}.")
    } else {
        format!("{provider} returned {status}: {detail}")
    }
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_signature_matches_the_rfc_4231_vector() {
        assert_eq!(
            sign("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn signature_header_covers_the_raw_body() {
        let secret = "whsec_test";
        let body = br#"{"event":"order.created"}"#;
        let signature = sign(secret, body);
        assert!(signature.starts_with("sha256="));
        assert_eq!(signature.len(), "sha256=".len() + 64);
        assert_eq!(signature, sign(secret, body));
        assert_ne!(signature, sign(secret, br#"{"event":"order.paid"}"#));
        assert_ne!(signature, sign("other-secret", body));
    }

    #[test]
    fn api_key_hash_is_lowercase_sha256() {
        let hash = hash_api_key("azk_abcdef");
        assert_eq!(hash.len(), 64);
        assert!(
            hash.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_eq!(hash, hash_api_key("azk_abcdef"));
        assert_ne!(hash, hash_api_key("azk_abcdee"));
        assert_eq!(
            hash_api_key("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn generated_api_keys_are_prefixed_and_32_hex() {
        let token = generate_api_key().expect("token");
        assert!(token.starts_with("azk_"));
        assert_eq!(token.len(), 36);
        assert!(
            token[4..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_ne!(token, generate_api_key().expect("second token"));
    }

    #[test]
    fn subscriptions_match_named_events_and_the_wildcard() {
        assert!(endpoint_subscribed(
            &["order.paid".to_string()],
            "order.paid"
        ));
        assert!(endpoint_subscribed(&["*".to_string()], "order.paid"));
        assert!(!endpoint_subscribed(
            &["order.paid".to_string()],
            "return.approved"
        ));
    }

    #[test]
    fn webhook_urls_must_be_absolute_http_or_https() {
        assert!(valid_http_url("https://example.com/hooks/storeops"));
        assert!(valid_http_url("HTTP://localhost:8080/hook?x=1"));
        assert!(valid_http_url("https://[::1]:8443/hook"));
        assert!(!valid_http_url("ftp://example.com/hook"));
        assert!(!valid_http_url("example.com/hook"));
        assert!(!valid_http_url("https://"));
        assert!(!valid_http_url("https://exa mple.com"));
        assert!(!valid_http_url(""));
    }

    #[test]
    fn failures_retry_until_the_attempt_limit() {
        assert_eq!(notifications::backoff_seconds(1), 60);
        assert_eq!(notifications::backoff_seconds(2), 300);
        assert_eq!(notifications::backoff_seconds(3), 900);
        assert_eq!(notifications::backoff_seconds(4), 3_600);
        assert!(retry_schedule(1).expect("first retry") > now_iso());
        assert!(retry_schedule(4).expect("fourth retry") > now_iso());
        assert_eq!(retry_schedule(notifications::MAX_ATTEMPTS), None);
    }

    async fn store() -> Store {
        let database = libsql::Builder::new_local(":memory:")
            .build()
            .await
            .expect("open");
        let store = Store::new(database).expect("store");
        store
            .conn()
            .execute(
                "CREATE TABLE storeops_webhook_endpoints (
                    id TEXT PRIMARY KEY, url TEXT NOT NULL, secret TEXT NOT NULL,
                    events TEXT NOT NULL DEFAULT '[]', active INTEGER NOT NULL DEFAULT 1,
                    created_at TEXT NOT NULL
                )",
                (),
            )
            .await
            .expect("endpoints");
        store
            .conn()
            .execute(
                "CREATE TABLE storeops_webhook_deliveries (
                    id TEXT PRIMARY KEY, endpoint_id TEXT NOT NULL, event TEXT NOT NULL,
                    payload TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
                    attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT NOT NULL DEFAULT '',
                    created_at TEXT NOT NULL, delivered_at TEXT NOT NULL DEFAULT '',
                    next_attempt_at TEXT NOT NULL DEFAULT ''
                )",
                (),
            )
            .await
            .expect("deliveries");
        store
            .conn()
            .execute(
                "INSERT INTO storeops_webhook_endpoints
                 (id, url, secret, events, active, created_at)
                 VALUES ('whk_1', 'https://example.com/hook', 'whsec_test', '[\"*\"]', 1, ?)",
                params![now_iso()],
            )
            .await
            .expect("endpoint");
        store
    }

    async fn insert_row(store: &Store, id: &str, status: &str, next_attempt_at: &str) {
        store
            .conn()
            .execute(
                "INSERT INTO storeops_webhook_deliveries
                 (id, endpoint_id, event, payload, status, attempts, last_error,
                  created_at, delivered_at, next_attempt_at)
                 VALUES (?, 'whk_1', 'order.created', '{}', ?, 0, '', ?, '', ?)",
                params![id, status, now_iso(), next_attempt_at],
            )
            .await
            .expect("delivery");
    }

    #[tokio::test]
    async fn dispatch_only_picks_up_due_pending_deliveries() {
        let store = store().await;
        insert_row(&store, "whd_due", "pending", "").await;
        insert_row(&store, "whd_past_due", "pending", "1970-01-01T00:00:00Z").await;
        insert_row(&store, "whd_waiting", "pending", "2999-01-01T00:00:00Z").await;
        insert_row(&store, "whd_sent", "sent", "").await;
        insert_row(&store, "whd_failed", "failed", "").await;

        let pending = pending_deliveries(store.conn()).await.expect("pending");
        let mut ids: Vec<&str> = pending.iter().map(|row| row.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["whd_due", "whd_past_due"]);
    }

    #[tokio::test]
    async fn a_failed_delivery_stays_pending_until_its_next_attempt() {
        let store = store().await;
        insert_row(&store, "whd_1", "pending", "").await;
        let next = retry_schedule(1).expect("retry");
        finish_delivery(store.conn(), "whd_1", 1, "pending", "boom", "", &next)
            .await
            .expect("finish");

        let mut rows = store
            .conn()
            .query(
                "SELECT status, attempts, next_attempt_at
                 FROM storeops_webhook_deliveries WHERE id = 'whd_1'",
                (),
            )
            .await
            .expect("query");
        let row = rows.next().await.expect("row").expect("row");
        assert_eq!(row.get::<String>(0).expect("status"), "pending");
        assert_eq!(row.get::<i64>(1).expect("attempts"), 1);
        assert_eq!(row.get::<String>(2).expect("next"), next);
        assert!(next > now_iso());
        assert!(
            pending_deliveries(store.conn())
                .await
                .expect("pending")
                .is_empty()
        );
    }
}
