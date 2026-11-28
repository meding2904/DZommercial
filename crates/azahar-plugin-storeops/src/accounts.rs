//! Customer account extras and the admin second factor.
//!
//! Addresses are CRUD rows owned by the signed-in customer. Password reset and
//! email verification tokens live in `storeops_auth_tokens`; only their SHA-256
//! hash is stored, and a used or expired row can never be redeemed twice. The
//! two-factor endpoints keep an RFC 6238 TOTP secret per administrator.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use azahar_auth::{hash_password, hash_token, new_token};
use azahar_httpapi::AppState;
use azahar_httpapi::UserEnvelope;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::{PENDING_2FA_KEY, SessionUser, login_with_ttl, ttl_for_role};
use azahar_httpapi::validate::{normalized_algerian_mobile, rune_len, valid_algerian_mobile};
use azahar_ids::new as new_id;
use azahar_store::{StoreError, format_time};
use base32::Alphabet;
use chrono::{Duration as ChronoDuration, Utc};
use hmac::{Hmac, Mac};
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha1::Sha1;
use tower_sessions::Session;

use crate::helpers;
use crate::notifications;

const ADDRESSES_PATH: &str = "/api/account/addresses";
const REORDER_PATH: &str = "/api/account/orders/{id}/reorder";
const ADDRESS_PATH: &str = "/api/account/addresses/{id}";
const FORGOT_PATH: &str = "/api/auth/password/forgot";
const RESET_PATH: &str = "/api/auth/password/reset";
const EMAIL_VERIFY_REQUEST_PATH: &str = "/api/auth/email/verify/request";
const EMAIL_VERIFY_PATH: &str = "/api/auth/email/verify";
const TWO_FACTOR_SETUP_PATH: &str = "/api/plugins/storeops/admin/2fa/setup";
const TWO_FACTOR_ENABLE_PATH: &str = "/api/plugins/storeops/admin/2fa/enable";
const TWO_FACTOR_VERIFY_PATH: &str = "/api/auth/2fa/verify";

const ADDRESS_COLUMNS: &str =
    "id, label, name, phone, address, wilaya_code, commune_name, is_default";

const MAX_LABEL: usize = 40;
const MAX_NAME: usize = 120;
const MAX_ADDRESS: usize = 300;
const MAX_COMMUNE: usize = 120;

const MIN_PASSWORD: usize = 10;
const MAX_PASSWORD: usize = 200;
const RESET_TTL_HOURS: i64 = 1;
const EMAIL_VERIFY_TTL_HOURS: i64 = 24;

const TOTP_SECRET_BYTES: usize = 20;
const TOTP_STEP_SECONDS: u64 = 30;
const TOTP_DIGITS: u32 = 6;
const TOTP_ISSUER: &str = "Azahar";

type HmacSha1 = Hmac<Sha1>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            ADDRESSES_PATH,
            get(list_addresses)
                .post(create_address)
                .patch(update_address_in_body)
                .delete(delete_address_in_body),
        )
        .route(ADDRESS_PATH, patch(update_address).delete(delete_address))
        .route(FORGOT_PATH, post(forgot_password))
        .route(RESET_PATH, post(reset_password))
        .route(EMAIL_VERIFY_REQUEST_PATH, post(request_email_verify))
        .route(EMAIL_VERIFY_PATH, post(verify_email))
        .route(TWO_FACTOR_SETUP_PATH, post(two_factor_setup))
        .route(TWO_FACTOR_ENABLE_PATH, post(two_factor_enable))
        .route(TWO_FACTOR_VERIFY_PATH, post(two_factor_verify))
        .route(REORDER_PATH, post(reorder))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct VerifyTwoFactorPayload {
    code: String,
}

async fn two_factor_verify(
    State(state): State<AppState>,
    session: Session,
    request: Request,
) -> Result<Response, ApiProblem> {
    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: VerifyTwoFactorPayload = helpers::parse_body(&bytes)?;
    let code = payload.code.trim();
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "code".to_string(),
                "Enter the six-digit code from your authenticator app.".to_string(),
            )]),
        ));
    }
    let Some(user_id) = session
        .get::<String>(PENDING_2FA_KEY)
        .await
        .map_err(|_| internal_error())?
    else {
        return Err(problem(401, "unauthorized", "Start signing in again."));
    };
    let user = state
        .store
        .user_by_id(&user_id)
        .await
        .map_err(|_| internal_error())?;
    let sealed = {
        let mut rows = state
            .store
            .conn()
            .query(
                "SELECT secret FROM storeops_admin_2fa WHERE user_id = ? AND enabled = 1",
                params![user.id.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => row.get::<String>(0).map_err(|_| internal_error())?,
            None => {
                return Err(problem(401, "unauthorized", "Start signing in again."));
            }
        }
    };
    let secret = azahar_secrets::SecretBox::new(&state.cfg.plugin_secret_key)
        .decrypt(&sealed)
        .map_err(|_| internal_error())?;
    let secret = String::from_utf8(secret).map_err(|_| internal_error())?;
    let Some(secret_bytes) = decode_secret(&secret) else {
        return Err(internal_error());
    };
    if !verify_totp(&secret_bytes, code, unix_now()) {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "code".to_string(),
                "That code is not valid right now.".to_string(),
            )]),
        ));
    }

    login_with_ttl(
        &session,
        &user.id,
        ttl_for_role(&user.role, state.session_ttl()),
    )
    .await
    .map_err(|_| internal_error())?;
    Ok(json_response(200, &UserEnvelope::from(&user)))
}

async fn reorder(
    State(state): State<AppState>,
    session_user: SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    let order = state
        .store
        .order_by_id(&id)
        .await
        .map_err(|error| match error {
            StoreError::NotFound => problem(404, "not_found", "Order not found."),
            _ => internal_error(),
        })?;
    if order.user_id.as_deref() != Some(user.id.as_str()) {
        return Err(problem(404, "not_found", "Order not found."));
    }
    let items = state
        .store
        .order_items(&order.id)
        .await
        .map_err(|_| internal_error())?;
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let product = state.store.product_by_id(&item.product_id, true).await.ok();
        let available = product
            .as_ref()
            .is_some_and(|product| product.stock >= item.quantity && product.active);
        lines.push(json!({
            "product_id": item.product_id,
            "slug": item.slug,
            "name": item.name,
            "image": item.image,
            "options": item.options,
            "quantity": item.quantity,
            "unit_price_cents": product.as_ref().map_or(item.unit_price_cents, |product| product.effective_price_cents(Utc::now())),
            "available": available,
        }));
    }
    Ok(json_response(
        200,
        &json!({ "order": { "id": order.id, "number": order.number }, "items": lines }),
    ))
}

/// One saved delivery address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Address {
    pub id: String,
    pub label: String,
    pub name: String,
    pub phone: String,
    pub address: String,
    pub wilaya_code: i64,
    pub commune_name: String,
    pub is_default: bool,
}

/// `POST /api/account/addresses` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AddressCreatePayload {
    pub label: String,
    pub name: String,
    pub phone: String,
    pub address: String,
    pub wilaya_code: i64,
    pub commune_name: String,
    pub is_default: bool,
}

/// `PATCH /api/account/addresses/{id}` body: absent fields keep their value.
/// The collection form of `PATCH` carries the target in `id`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AddressUpdatePayload {
    pub id: String,
    pub label: Option<String>,
    pub name: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub wilaya_code: Option<i64>,
    pub commune_name: Option<String>,
    pub is_default: Option<bool>,
}

/// `DELETE /api/account/addresses` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AddressDeletePayload {
    id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ForgotPayload {
    email: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ResetPayload {
    token: String,
    password: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct VerifyPayload {
    token: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct EnableTwoFactorPayload {
    code: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SetupTwoFactorPayload {
    code: Option<String>,
}

/// A trimmed address before validation.
#[derive(Debug)]
struct AddressDraft {
    label: String,
    name: String,
    phone: String,
    address: String,
    wilaya_code: i64,
    commune_name: String,
    is_default: bool,
}

impl From<AddressCreatePayload> for AddressDraft {
    fn from(payload: AddressCreatePayload) -> Self {
        Self {
            label: payload.label,
            name: payload.name,
            phone: payload.phone,
            address: payload.address,
            wilaya_code: payload.wilaya_code,
            commune_name: payload.commune_name,
            is_default: payload.is_default,
        }
    }
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

fn address_not_found() -> ApiProblem {
    problem(404, "not_found", "Address not found.")
}

fn invalid_token() -> ApiProblem {
    problem_fields(
        422,
        "validation_error",
        "Check the marked fields.",
        HashMap::from([(
            "token".to_string(),
            "This link is invalid or has expired.".to_string(),
        )]),
    )
}

fn dev_auth_tokens() -> bool {
    std::env::var("AZAHAR_DEV_AUTH_TOKENS").is_ok_and(|value| value.trim() == "1")
}

/// The reset page URL the email template renders as `{{link}}`.
fn password_reset_link(app_origin: &str, token: &str) -> String {
    format!("{}/account?reset={token}", app_origin.trim_end_matches('/'))
}

fn ok_response(status: u16, dev_token: Option<String>) -> Response {
    match dev_token {
        Some(token) => json_response(status, &json!({ "ok": true, "token": token })),
        None => json_response(status, &json!({ "ok": true })),
    }
}

fn validate_draft(draft: AddressDraft) -> Result<AddressDraft, ApiProblem> {
    let label = draft.label.trim().to_string();
    let name = draft.name.trim().to_string();
    let address = draft.address.trim().to_string();
    let commune_name = draft.commune_name.trim().to_string();

    let mut fields = HashMap::new();
    if rune_len(&label) > MAX_LABEL {
        fields.insert(
            "label".to_string(),
            format!("Use at most {MAX_LABEL} characters."),
        );
    }
    if name.is_empty() || rune_len(&name) > MAX_NAME {
        fields.insert(
            "name".to_string(),
            format!("Enter the recipient's name, up to {MAX_NAME} characters."),
        );
    }
    if !valid_algerian_mobile(&draft.phone) {
        fields.insert(
            "phone".to_string(),
            "Enter a valid Algerian mobile number.".to_string(),
        );
    }
    if address.is_empty() || rune_len(&address) > MAX_ADDRESS {
        fields.insert(
            "address".to_string(),
            format!("Enter the delivery address, up to {MAX_ADDRESS} characters."),
        );
    }
    if !(1..=58).contains(&draft.wilaya_code) {
        fields.insert(
            "wilaya_code".to_string(),
            "Choose a wilaya from 1 to 58.".to_string(),
        );
    }
    if commune_name.is_empty() || rune_len(&commune_name) > MAX_COMMUNE {
        fields.insert(
            "commune_name".to_string(),
            format!("Enter the commune, up to {MAX_COMMUNE} characters."),
        );
    }
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let phone = normalized_algerian_mobile(&draft.phone).unwrap_or_default();
    Ok(AddressDraft {
        label,
        name,
        phone,
        address,
        wilaya_code: draft.wilaya_code,
        commune_name,
        is_default: draft.is_default,
    })
}

fn scan_address(row: &Row) -> Result<Address, StoreError> {
    let is_default: i64 = row.get(7)?;
    Ok(Address {
        id: row.get(0)?,
        label: row.get(1)?,
        name: row.get(2)?,
        phone: row.get(3)?,
        address: row.get(4)?,
        wilaya_code: row.get(5)?,
        commune_name: row.get(6)?,
        is_default: is_default != 0,
    })
}

async fn load_address(
    conn: &Connection,
    user_id: &str,
    id: &str,
) -> Result<Option<Address>, StoreError> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {ADDRESS_COLUMNS} FROM storeops_addresses WHERE id = ? AND user_id = ?"
            ),
            params![id, user_id],
        )
        .await?;
    match rows.next().await? {
        Some(row) => scan_address(&row).map(Some),
        None => Ok(None),
    }
}

/// `GET /api/account/addresses`.
async fn list_addresses(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {ADDRESS_COLUMNS} FROM storeops_addresses
                 WHERE user_id = ?
                 ORDER BY is_default DESC, created_at DESC, id DESC"
            ),
            params![user.id],
        )
        .await
        .map_err(|_| internal_error())?;
    let mut addresses = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        addresses.push(scan_address(&row).map_err(|_| internal_error())?);
    }
    Ok(json_response(200, &json!({ "addresses": addresses })))
}

/// `POST /api/account/addresses`.
async fn create_address(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: AddressCreatePayload = helpers::parse_body(&bytes)?;
    let draft = validate_draft(AddressDraft::from(payload))?;

    let now = helpers::now_iso();
    let address = Address {
        id: new_id("adr"),
        label: draft.label,
        name: draft.name,
        phone: draft.phone,
        address: draft.address,
        wilaya_code: draft.wilaya_code,
        commune_name: draft.commune_name,
        is_default: draft.is_default,
    };

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    if address.is_default
        && tx
            .conn()
            .execute(
                "UPDATE storeops_addresses SET is_default = 0, updated_at = ? WHERE user_id = ?",
                params![now.clone(), user.id.clone()],
            )
            .await
            .is_err()
    {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }
    let written = tx
        .conn()
        .execute(
            "INSERT INTO storeops_addresses
                (id, user_id, label, name, phone, address, wilaya_code, commune_name,
                 is_default, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                address.id.clone(),
                user.id.clone(),
                address.label.clone(),
                address.name.clone(),
                address.phone.clone(),
                address.address.clone(),
                address.wilaya_code,
                address.commune_name.clone(),
                if address.is_default { 1_i64 } else { 0_i64 },
                now.clone(),
                now,
            ],
        )
        .await;
    match written {
        Ok(_) => tx.commit().await.map_err(|_| internal_error())?,
        Err(_) => {
            let _ = tx.rollback().await;
            return Err(internal_error());
        }
    }

    Ok(json_response(201, &json!({ "address": address })))
}

/// `PATCH /api/account/addresses/{id}`.
async fn update_address(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: AddressUpdatePayload = helpers::parse_body(&bytes)?;
    apply_update(&state, &user.id, &id, payload).await
}

/// `PATCH /api/account/addresses` with the target in the body.
async fn update_address_in_body(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: AddressUpdatePayload = helpers::parse_body(&bytes)?;
    let id = payload.id.trim().to_string();
    if id.is_empty() {
        return Err(fields_problem(HashMap::from([(
            "id".to_string(),
            "Choose an address.".to_string(),
        )])));
    }
    apply_update(&state, &user.id, &id, payload).await
}

async fn apply_update(
    state: &AppState,
    user_id: &str,
    id: &str,
    payload: AddressUpdatePayload,
) -> Result<Response, ApiProblem> {
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let existing = match load_address(tx.conn(), user_id, id).await {
        Ok(Some(existing)) => existing,
        Ok(None) => {
            let _ = tx.rollback().await;
            return Err(address_not_found());
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return Err(internal_error());
        }
    };

    let draft = match validate_draft(AddressDraft {
        label: payload.label.unwrap_or(existing.label),
        name: payload.name.unwrap_or(existing.name),
        phone: payload.phone.unwrap_or(existing.phone),
        address: payload.address.unwrap_or(existing.address),
        wilaya_code: payload.wilaya_code.unwrap_or(existing.wilaya_code),
        commune_name: payload.commune_name.unwrap_or(existing.commune_name),
        is_default: payload.is_default.unwrap_or(existing.is_default),
    }) {
        Ok(draft) => draft,
        Err(problem) => {
            let _ = tx.rollback().await;
            return Err(problem);
        }
    };

    let now = helpers::now_iso();
    if draft.is_default
        && tx
            .conn()
            .execute(
                "UPDATE storeops_addresses SET is_default = 0, updated_at = ?
                 WHERE user_id = ? AND id <> ?",
                params![now.clone(), user_id, id],
            )
            .await
            .is_err()
    {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }

    let written = tx
        .conn()
        .execute(
            "UPDATE storeops_addresses
             SET label = ?, name = ?, phone = ?, address = ?, wilaya_code = ?,
                 commune_name = ?, is_default = ?, updated_at = ?
             WHERE id = ? AND user_id = ?",
            params![
                draft.label.clone(),
                draft.name.clone(),
                draft.phone.clone(),
                draft.address.clone(),
                draft.wilaya_code,
                draft.commune_name.clone(),
                if draft.is_default { 1_i64 } else { 0_i64 },
                now,
                id,
                user_id,
            ],
        )
        .await;
    match written {
        Ok(0) => {
            let _ = tx.rollback().await;
            return Err(address_not_found());
        }
        Ok(_) => tx.commit().await.map_err(|_| internal_error())?,
        Err(_) => {
            let _ = tx.rollback().await;
            return Err(internal_error());
        }
    }

    let address = Address {
        id: id.to_string(),
        label: draft.label,
        name: draft.name,
        phone: draft.phone,
        address: draft.address,
        wilaya_code: draft.wilaya_code,
        commune_name: draft.commune_name,
        is_default: draft.is_default,
    };
    Ok(json_response(200, &json!({ "address": address })))
}

/// `DELETE /api/account/addresses/{id}`.
async fn delete_address(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;
    remove_address(&state, &user.id, &id).await
}

/// `DELETE /api/account/addresses` with the target in the body.
async fn delete_address_in_body(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: AddressDeletePayload = helpers::parse_body(&bytes)?;
    let id = payload.id.trim().to_string();
    if id.is_empty() {
        return Err(fields_problem(HashMap::from([(
            "id".to_string(),
            "Choose an address.".to_string(),
        )])));
    }
    remove_address(&state, &user.id, &id).await
}

async fn remove_address(state: &AppState, user_id: &str, id: &str) -> Result<Response, ApiProblem> {
    let deleted = state
        .store
        .conn()
        .execute(
            "DELETE FROM storeops_addresses WHERE id = ? AND user_id = ?",
            params![id, user_id],
        )
        .await
        .map_err(|_| internal_error())?;
    if deleted == 0 {
        return Err(address_not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Inserts one single-use token row. Only [`hash_token`] is stored, and the
/// caller keeps the plaintext for the notification or the dev response.
async fn insert_token(
    conn: &Connection,
    user_id: &str,
    kind: &str,
    ttl: ChronoDuration,
) -> Result<String, ApiProblem> {
    let token = new_token().map_err(|_| internal_error())?;
    let now = Utc::now();
    conn.execute(
        "INSERT INTO storeops_auth_tokens
            (id, user_id, kind, token_hash, expires_at, used_at, created_at)
         VALUES (?, ?, ?, ?, ?, '', ?)",
        params![
            new_id("tok"),
            user_id,
            kind,
            hash_token(&token),
            format_time(&(now + ttl)),
            format_time(&now),
        ],
    )
    .await
    .map_err(|_| internal_error())?;
    Ok(token)
}

/// `POST /api/auth/password/forgot`: the 202 body never reveals whether the
/// address exists. The plaintext token is only returned in development when
/// `AZAHAR_DEV_AUTH_TOKENS=1`.
async fn forgot_password(
    State(state): State<AppState>,
    request: Request,
) -> Result<Response, ApiProblem> {
    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: ForgotPayload = helpers::parse_body(&bytes)?;
    let email = payload.email.trim().to_lowercase();

    let mut dev_token = None;
    if !email.is_empty() {
        match state.store.user_by_email(&email).await {
            Ok(user) => {
                let issued = insert_token(
                    state.store.conn(),
                    &user.id,
                    "password_reset",
                    ChronoDuration::hours(RESET_TTL_HOURS),
                )
                .await;
                match issued {
                    Ok(token) => {
                        let link = password_reset_link(&state.cfg.app_origin, &token);
                        let queued = notifications::enqueue(
                            &state.store,
                            "email",
                            &user.email,
                            "password_reset",
                            "en",
                            &json!({ "token": token, "name": user.name, "link": link }),
                        )
                        .await;
                        if queued.is_err() {
                            tracing::warn!("password reset notification could not be queued");
                        }
                        dev_token = Some(token);
                    }
                    Err(_) => tracing::warn!("password reset token could not be stored"),
                }
            }
            Err(StoreError::NotFound) => {}
            Err(_) => tracing::warn!("password reset account lookup failed"),
        }
    }

    let dev_token = dev_token.filter(|_| dev_auth_tokens());
    Ok(ok_response(202, dev_token))
}

/// `POST /api/auth/password/reset`.
async fn reset_password(
    State(state): State<AppState>,
    request: Request,
) -> Result<Response, ApiProblem> {
    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: ResetPayload = helpers::parse_body(&bytes)?;

    let mut fields = HashMap::new();
    if !(MIN_PASSWORD..=MAX_PASSWORD).contains(&rune_len(&payload.password)) {
        fields.insert(
            "password".to_string(),
            format!("Use between {MIN_PASSWORD} and {MAX_PASSWORD} characters."),
        );
    }
    let token = payload.token.trim().to_string();
    if token.is_empty() {
        fields.insert(
            "token".to_string(),
            "This reset link is invalid or has expired.".to_string(),
        );
    }
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let password = payload.password;
    let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|_| internal_error())?
        .map_err(|_| internal_error())?;
    let token_hash = hash_token(&token);
    let now = helpers::now_iso();

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let record = {
        let mut rows = tx
            .conn()
            .query(
                "SELECT id, user_id FROM storeops_auth_tokens
                 WHERE token_hash = ? AND kind = 'password_reset'
                   AND used_at = '' AND expires_at > ?",
                params![token_hash, now.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => Some((
                row.get::<String>(0).map_err(|_| internal_error())?,
                row.get::<String>(1).map_err(|_| internal_error())?,
            )),
            None => None,
        }
    };
    let Some((token_id, user_id)) = record else {
        let _ = tx.rollback().await;
        return Err(invalid_token());
    };

    let updated = tx
        .conn()
        .execute(
            "UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?",
            params![password_hash, now.clone(), user_id.clone()],
        )
        .await
        .map_err(|_| internal_error())?;
    if updated == 0 {
        let _ = tx.rollback().await;
        return Err(invalid_token());
    }
    let marked = tx
        .conn()
        .execute(
            "UPDATE storeops_auth_tokens SET used_at = ? WHERE id = ?",
            params![now.clone(), token_id.clone()],
        )
        .await
        .map_err(|_| internal_error())?;
    if marked == 0 {
        let _ = tx.rollback().await;
        return Err(invalid_token());
    }
    tx.conn()
        .execute(
            "DELETE FROM storeops_auth_tokens
             WHERE user_id = ? AND kind = 'password_reset' AND id <> ?",
            params![user_id, token_id],
        )
        .await
        .map_err(|_| internal_error())?;
    tx.commit().await.map_err(|_| internal_error())?;

    Ok(ok_response(200, None))
}

/// `POST /api/auth/email/verify/request`: issues a 24-hour token for the
/// signed-in account and queues the email.
async fn request_email_verify(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let token = insert_token(
        state.store.conn(),
        &user.id,
        "email_verify",
        ChronoDuration::hours(EMAIL_VERIFY_TTL_HOURS),
    )
    .await?;
    let queued = notifications::enqueue(
        &state.store,
        "email",
        &user.email,
        "email_verify",
        "en",
        &json!({ "token": token, "name": user.name }),
    )
    .await;
    if queued.is_err() {
        tracing::warn!("email verification notification could not be queued");
    }

    let dev_token = if dev_auth_tokens() { Some(token) } else { None };
    Ok(ok_response(202, dev_token))
}

/// `POST /api/auth/email/verify`.
async fn verify_email(
    State(state): State<AppState>,
    request: Request,
) -> Result<Response, ApiProblem> {
    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: VerifyPayload = helpers::parse_body(&bytes)?;
    let token = payload.token.trim().to_string();
    if token.is_empty() {
        return Err(invalid_token());
    }
    let token_hash = hash_token(&token);
    let now = helpers::now_iso();

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let record = {
        let mut rows = tx
            .conn()
            .query(
                "SELECT id, user_id FROM storeops_auth_tokens
                 WHERE token_hash = ? AND kind = 'email_verify'
                   AND used_at = '' AND expires_at > ?",
                params![token_hash, now.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => Some((
                row.get::<String>(0).map_err(|_| internal_error())?,
                row.get::<String>(1).map_err(|_| internal_error())?,
            )),
            None => None,
        }
    };
    let Some((token_id, user_id)) = record else {
        let _ = tx.rollback().await;
        return Err(invalid_token());
    };

    let marked = tx
        .conn()
        .execute(
            "UPDATE storeops_auth_tokens SET used_at = ? WHERE id = ?",
            params![now, token_id],
        )
        .await
        .map_err(|_| internal_error())?;
    if marked == 0 {
        let _ = tx.rollback().await;
        return Err(invalid_token());
    }
    tx.conn()
        .execute(
            "UPDATE users SET email_verified = 1 WHERE id = ?",
            params![user_id],
        )
        .await
        .map_err(|_| internal_error())?;
    tx.commit().await.map_err(|_| internal_error())?;

    Ok(ok_response(200, None))
}

/// `POST /api/plugins/storeops/admin/2fa/setup`: writes a fresh secret and
/// keeps the factor disabled until a code proves the authenticator is set up.
///
/// An already enabled factor is only replaced when the caller proves possession
/// with a current code; otherwise a lost session could silently swap the secret.
async fn two_factor_setup(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: SetupTwoFactorPayload = if bytes.iter().all(u8::is_ascii_whitespace) {
        SetupTwoFactorPayload::default()
    } else {
        helpers::parse_body(&bytes)?
    };

    let existing = {
        let mut rows = state
            .store
            .conn()
            .query(
                "SELECT secret, enabled FROM storeops_admin_2fa WHERE user_id = ?",
                params![user.id.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => Some((
                row.get::<String>(0).map_err(|_| internal_error())?,
                row.get::<i64>(1).map_err(|_| internal_error())? != 0,
            )),
            None => None,
        }
    };

    if let Some((sealed, true)) = existing {
        let secret = azahar_secrets::SecretBox::new(&state.cfg.plugin_secret_key)
            .decrypt(&sealed)
            .map_err(|_| internal_error())?;
        let secret = String::from_utf8(secret).map_err(|_| internal_error())?;
        let Some(secret_bytes) = decode_secret(&secret) else {
            return Err(internal_error());
        };
        let valid = payload
            .code
            .as_deref()
            .is_some_and(|code| verify_totp(&secret_bytes, code.trim(), unix_now()));
        if !valid {
            return Err(problem_fields(
                422,
                "validation_error",
                "Check the marked fields.",
                HashMap::from([(
                    "code".to_string(),
                    "Enter a current code from your authenticator app to replace the enabled factor."
                        .to_string(),
                )]),
            ));
        }
    }

    let secret = encode_secret(&secret_bytes());
    let sealed = azahar_secrets::SecretBox::new(&state.cfg.plugin_secret_key)
        .encrypt(secret.as_bytes())
        .map_err(|_| internal_error())?;
    let now = helpers::now_iso();
    state
        .store
        .conn()
        .execute(
            "INSERT INTO storeops_admin_2fa
                (user_id, secret, enabled, recovery_codes, created_at, updated_at)
             VALUES (?, ?, 0, '[]', ?, ?)
             ON CONFLICT(user_id) DO UPDATE SET
                secret = excluded.secret,
                enabled = 0,
                updated_at = excluded.updated_at",
            params![user.id.clone(), sealed, now.clone(), now],
        )
        .await
        .map_err(|_| internal_error())?;

    let url = otpauth_url(TOTP_ISSUER, &user.email, &secret);
    Ok(json_response(
        200,
        &json!({ "secret": secret, "otpauth_url": url }),
    ))
}

/// `POST /api/plugins/storeops/admin/2fa/enable`.
async fn two_factor_enable(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: EnableTwoFactorPayload = helpers::parse_body(&bytes)?;

    let secret = {
        let mut rows = state
            .store
            .conn()
            .query(
                "SELECT secret FROM storeops_admin_2fa WHERE user_id = ?",
                params![user.id.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => row.get::<String>(0).map_err(|_| internal_error())?,
            None => {
                return Err(problem(
                    409,
                    "conflict",
                    "Start two-factor setup before enabling it.",
                ));
            }
        }
    };
    let secret = azahar_secrets::SecretBox::new(&state.cfg.plugin_secret_key)
        .decrypt(&secret)
        .map_err(|_| internal_error())?;
    let secret = String::from_utf8(secret).map_err(|_| internal_error())?;
    let Some(secret_bytes) = decode_secret(&secret) else {
        return Err(internal_error());
    };
    if !verify_totp(&secret_bytes, payload.code.trim(), unix_now()) {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "code".to_string(),
                "Enter the current code from your authenticator app.".to_string(),
            )]),
        ));
    }

    state
        .store
        .conn()
        .execute(
            "UPDATE storeops_admin_2fa SET enabled = 1, updated_at = ? WHERE user_id = ?",
            params![helpers::now_iso(), user.id],
        )
        .await
        .map_err(|_| internal_error())?;

    Ok(json_response(200, &json!({ "enabled": true })))
}

fn unix_now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap_or(0)
}

/// 20 bytes from the operating system CSPRNG, the same source `azahar_ids`
/// uses for identifiers.
fn secret_bytes() -> [u8; TOTP_SECRET_BYTES] {
    let mut bytes = [0u8; TOTP_SECRET_BYTES];
    let mut filled = 0;
    while filled < TOTP_SECRET_BYTES {
        let id = new_id("totp");
        let hex = id.rsplit_once('_').map_or(id.as_str(), |(_, hex)| hex);
        let digits = hex.as_bytes();
        let mut index = 0;
        while index + 1 < digits.len() && filled < TOTP_SECRET_BYTES {
            if let (Some(high), Some(low)) =
                (hex_digit(digits[index]), hex_digit(digits[index + 1]))
            {
                bytes[filled] = (high << 4) | low;
                filled += 1;
            }
            index += 2;
        }
    }
    bytes
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn encode_secret(bytes: &[u8]) -> String {
    base32::encode(Alphabet::Rfc4648 { padding: false }, bytes)
}

fn decode_secret(secret: &str) -> Option<Vec<u8>> {
    base32::decode(
        Alphabet::Rfc4648 { padding: false },
        &secret.trim().to_ascii_uppercase(),
    )
}

/// RFC 6238 TOTP over HMAC-SHA1: a 30-second step and six digits.
fn totp_code(secret: &[u8], unix_seconds: u64) -> String {
    let counter = unix_seconds / TOTP_STEP_SECONDS;
    let mut mac = HmacSha1::new_from_slice(secret).expect("HMAC accepts keys of any size");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    format!("{:06}", binary % 1_000_000)
}

/// Accepts the current step and its immediate neighbours, so a slightly early
/// or late client still works without widening the window further.
fn verify_totp(secret: &[u8], code: &str, unix_seconds: u64) -> bool {
    if code.len() != TOTP_DIGITS as usize || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let step = unix_seconds / TOTP_STEP_SECONDS;
    let candidates = [step.checked_sub(1), Some(step), Some(step + 1)];
    candidates
        .into_iter()
        .flatten()
        .any(|candidate| totp_code(secret, candidate * TOTP_STEP_SECONDS) == code)
}

fn otpauth_url(issuer: &str, account: &str, secret: &str) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        encode_component(issuer),
        encode_component(account),
        encode_component(secret),
        encode_component(issuer),
        TOTP_DIGITS,
        TOTP_STEP_SECONDS,
    )
}

fn encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn totp_matches_the_rfc_6238_vectors() {
        assert_eq!(totp_code(RFC_SECRET, 59), "287082");
        assert_eq!(totp_code(RFC_SECRET, 1_111_111_109), "081804");
        assert_eq!(totp_code(RFC_SECRET, 1_111_111_111), "050471");
        assert_eq!(totp_code(RFC_SECRET, 1_234_567_890), "005924");
    }

    #[test]
    fn totp_verification_accepts_one_step_either_side() {
        let now = 1_111_111_109;
        let code = totp_code(RFC_SECRET, now);
        assert!(verify_totp(RFC_SECRET, &code, now));
        assert!(verify_totp(RFC_SECRET, &code, now + TOTP_STEP_SECONDS));
        assert!(verify_totp(RFC_SECRET, &code, now - TOTP_STEP_SECONDS));
        assert!(!verify_totp(RFC_SECRET, &code, now + 3 * TOTP_STEP_SECONDS));
        assert!(!verify_totp(RFC_SECRET, &code, now - 3 * TOTP_STEP_SECONDS));
        assert!(!verify_totp(RFC_SECRET, "12345", now));
        assert!(!verify_totp(RFC_SECRET, "abcdef", now));
        assert!(!verify_totp(RFC_SECRET, " 123456 ", now));
    }

    #[test]
    fn totp_codes_are_zero_padded_six_digits() {
        for second in [59, 1_111_111_109, 1_111_111_111, 1_234_567_890] {
            let code = totp_code(RFC_SECRET, second);
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        }
    }

    #[test]
    fn totp_secret_round_trips_through_base32() {
        assert_eq!(
            encode_secret(RFC_SECRET),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        );
        assert_eq!(
            decode_secret("gezdgnbvgy3tqojqgezdgnbvgy3tqojq"),
            Some(RFC_SECRET.to_vec())
        );
        assert_eq!(decode_secret("not base32!"), None);
    }

    #[test]
    fn generated_secret_is_twenty_bytes_of_base32() {
        let first = encode_secret(&secret_bytes());
        let second = encode_secret(&secret_bytes());
        assert_eq!(first.len(), 32);
        assert_ne!(first, second);
        assert_eq!(decode_secret(&first).map(|bytes| bytes.len()), Some(20));
    }

    #[test]
    fn otpauth_url_carries_the_secret_and_an_encoded_account() {
        let url = otpauth_url("Azahar", "admin@example.com", "ABCDEF");
        assert_eq!(
            url,
            "otpauth://totp/Azahar:admin%40example.com?secret=ABCDEF&issuer=Azahar&algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn password_reset_link_points_at_the_account_page() {
        assert_eq!(
            password_reset_link("https://shop.example", "tok_123"),
            "https://shop.example/account?reset=tok_123"
        );
        assert_eq!(
            password_reset_link("https://shop.example/", "tok_123"),
            "https://shop.example/account?reset=tok_123"
        );
        assert_eq!(
            password_reset_link("http://localhost:5173", "abc"),
            "http://localhost:5173/account?reset=abc"
        );
    }

    #[test]
    fn address_validation_marks_each_bad_field() {
        let problem = validate_draft(AddressDraft {
            label: String::new(),
            name: "  ".to_string(),
            phone: "123".to_string(),
            address: String::new(),
            wilaya_code: 0,
            commune_name: String::new(),
            is_default: false,
        })
        .expect_err("invalid address");
        assert_eq!(problem.status, StatusCode::UNPROCESSABLE_ENTITY);
        let fields = problem.fields.expect("fields");
        for key in ["name", "phone", "address", "wilaya_code", "commune_name"] {
            assert!(fields.contains_key(key), "missing {key}");
        }
    }

    #[test]
    fn address_validation_normalizes_the_phone_and_trims_text() {
        let draft = validate_draft(AddressDraft {
            label: " Home ".to_string(),
            name: " Amina ".to_string(),
            phone: "+213 555 00 01 11".to_string(),
            address: " 12 Rue Didouche Mourad ".to_string(),
            wilaya_code: 16,
            commune_name: " Alger ".to_string(),
            is_default: true,
        })
        .expect("valid address");
        assert_eq!(draft.label, "Home");
        assert_eq!(draft.phone, "0555000111");
        assert_eq!(draft.wilaya_code, 16);
        assert!(draft.is_default);
    }
}
