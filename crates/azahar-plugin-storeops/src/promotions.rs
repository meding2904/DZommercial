//! Coupons and promotions: the admin catalogue and the public validator.
//!
//! The discount rules mirror `Store::coupon_discount` in `azahar-store`, but
//! they live here as the pure [`discount_for`] helper so the storefront can
//! explain a refusal and the rules stay unit-testable without a database.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, patch, post};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{format_time, parse_time};
use chrono::{DateTime, Utc};
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::helpers;

const ADMIN_PROMOTIONS_PATH: &str = "/api/plugins/storeops/admin/promotions";
const ADMIN_PROMOTION_PATH: &str = "/api/plugins/storeops/admin/promotions/{id}";
const COUPON_VALIDATE_PATH: &str = "/api/plugins/storeops/coupons/validate";

const PROMOTION_COLUMNS: &str = "id, name, kind, value, min_subtotal_cents, code, active,
    starts_at, ends_at, usage_limit, used_count, created_at, updated_at";

const KINDS: [&str; 3] = ["percent", "fixed", "free_shipping"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(ADMIN_PROMOTIONS_PATH, get(list).post(create))
        .route(ADMIN_PROMOTION_PATH, patch(update).delete(deactivate))
        .route(COUPON_VALIDATE_PATH, post(validate_coupon))
}

/// A promotion as the admin catalogue renders it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Promotion {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub value: i64,
    pub min_subtotal_cents: i64,
    pub code: String,
    pub active: bool,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub usage_limit: i64,
    pub used_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// The fields [`discount_for`] needs, independent of storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotionTerms {
    pub kind: String,
    pub value: i64,
    pub min_subtotal_cents: i64,
    pub active: bool,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub usage_limit: i64,
    pub used_count: i64,
}

/// Why a code cannot be applied. The messages match the checkout refusals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CouponRefusal {
    Inactive,
    NotStarted,
    Expired,
    Minimum { min_subtotal_cents: i64 },
    UsageLimit,
}

impl CouponRefusal {
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Inactive => "This code is not valid.".to_string(),
            Self::NotStarted => "This code is not active yet.".to_string(),
            Self::Expired => "This code has expired.".to_string(),
            Self::Minimum { min_subtotal_cents } => format!(
                "This code needs an order of at least {} DZD.",
                min_subtotal_cents / 100
            ),
            Self::UsageLimit => "This code has reached its usage limit.".to_string(),
        }
    }
}

/// Applies one promotion to a cart subtotal and its delivery fee.
///
/// `free_shipping` returns the delivery fee, so the caller can waive it in the
/// same total the other kinds discount. Every kind clamps to subtotal plus
/// shipping.
pub fn discount_for(
    terms: &PromotionTerms,
    subtotal_cents: i64,
    shipping_cents: i64,
    now: DateTime<Utc>,
) -> Result<i64, CouponRefusal> {
    if !terms.active {
        return Err(CouponRefusal::Inactive);
    }
    if let Some(start) = terms.starts_at
        && now < start
    {
        return Err(CouponRefusal::NotStarted);
    }
    if let Some(end) = terms.ends_at
        && now > end
    {
        return Err(CouponRefusal::Expired);
    }
    if subtotal_cents < terms.min_subtotal_cents {
        return Err(CouponRefusal::Minimum {
            min_subtotal_cents: terms.min_subtotal_cents,
        });
    }
    if terms.usage_limit > 0 && terms.used_count >= terms.usage_limit {
        return Err(CouponRefusal::UsageLimit);
    }

    let subtotal = subtotal_cents.max(0);
    let shipping = shipping_cents.max(0);
    let discount = match terms.kind.as_str() {
        "percent" => subtotal.saturating_mul(terms.value.clamp(1, 90)) / 100,
        "fixed" => terms.value.clamp(0, subtotal),
        "free_shipping" => shipping,
        _ => 0,
    };
    Ok(discount.clamp(0, subtotal.saturating_add(shipping)))
}

impl Promotion {
    fn terms(&self) -> PromotionTerms {
        PromotionTerms {
            kind: self.kind.clone(),
            value: self.value,
            min_subtotal_cents: self.min_subtotal_cents,
            active: self.active,
            starts_at: self.starts_at.as_deref().and_then(parse_time),
            ends_at: self.ends_at.as_deref().and_then(parse_time),
            usage_limit: self.usage_limit,
            used_count: self.used_count,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromotionCreatePayload {
    pub name: String,
    pub kind: String,
    pub value: i64,
    pub min_subtotal_cents: i64,
    pub code: String,
    pub active: Option<bool>,
    pub starts_at: String,
    pub ends_at: String,
    pub usage_limit: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromotionPatchPayload {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub value: Option<i64>,
    pub min_subtotal_cents: Option<i64>,
    pub code: Option<String>,
    pub active: Option<bool>,
    #[serde(deserialize_with = "double_option")]
    pub starts_at: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub ends_at: Option<Option<String>>,
    pub usage_limit: Option<i64>,
}

/// Distinguishes an absent key from an explicit `null`, so a patch can clear a
/// date that a create leaves empty.
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CouponValidatePayload {
    pub code: String,
    pub subtotal_cents: i64,
    #[serde(default)]
    pub shipping_cents: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CouponValidation {
    pub valid: bool,
    pub code: String,
    pub discount_cents: i64,
    pub kind: String,
    pub message: String,
}

/// A validated promotion, ready to insert or update.
struct PromotionDraft {
    name: String,
    kind: String,
    value: i64,
    min_subtotal_cents: i64,
    code: String,
    active: bool,
    starts_at: String,
    ends_at: String,
    usage_limit: i64,
}

impl PromotionDraft {
    fn from_create(payload: PromotionCreatePayload) -> Self {
        Self {
            name: payload.name,
            kind: payload.kind,
            value: payload.value,
            min_subtotal_cents: payload.min_subtotal_cents,
            code: payload.code,
            active: payload.active.unwrap_or(true),
            starts_at: payload.starts_at,
            ends_at: payload.ends_at,
            usage_limit: payload.usage_limit,
        }
    }

    fn from_promotion(promotion: &Promotion) -> Self {
        Self {
            name: promotion.name.clone(),
            kind: promotion.kind.clone(),
            value: promotion.value,
            min_subtotal_cents: promotion.min_subtotal_cents,
            code: promotion.code.clone(),
            active: promotion.active,
            starts_at: promotion.starts_at.clone().unwrap_or_default(),
            ends_at: promotion.ends_at.clone().unwrap_or_default(),
            usage_limit: promotion.usage_limit,
        }
    }

    fn apply(&mut self, patch: &PromotionPatchPayload) {
        if let Some(name) = &patch.name {
            self.name = name.clone();
        }
        if let Some(kind) = &patch.kind {
            self.kind = kind.clone();
        }
        if let Some(value) = patch.value {
            self.value = value;
        }
        if let Some(minimum) = patch.min_subtotal_cents {
            self.min_subtotal_cents = minimum;
        }
        if let Some(code) = &patch.code {
            self.code = code.clone();
        }
        if let Some(active) = patch.active {
            self.active = active;
        }
        if let Some(starts_at) = &patch.starts_at {
            self.starts_at = starts_at.clone().unwrap_or_default();
        }
        if let Some(ends_at) = &patch.ends_at {
            self.ends_at = ends_at.clone().unwrap_or_default();
        }
        if let Some(limit) = patch.usage_limit {
            self.usage_limit = limit;
        }
    }
}

/// Normalises the draft in place and returns one message per invalid field.
fn validate(draft: &mut PromotionDraft) -> HashMap<String, String> {
    let mut fields = HashMap::new();

    draft.name = draft.name.trim().to_string();
    if draft.name.is_empty() {
        fields.insert("name".to_string(), "Enter a name.".to_string());
    }

    draft.kind = draft.kind.trim().to_ascii_lowercase();
    if !KINDS.contains(&draft.kind.as_str()) {
        fields.insert(
            "kind".to_string(),
            "Choose percent, fixed or free shipping.".to_string(),
        );
    }

    draft.code = draft.code.trim().to_ascii_uppercase();
    let code_shape = (3..=40).contains(&draft.code.len())
        && draft
            .code
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'-');
    if !code_shape {
        fields.insert(
            "code".to_string(),
            "Use 3 to 40 characters: A-Z, 0-9 and hyphens.".to_string(),
        );
    }

    match draft.kind.as_str() {
        "percent" => {
            if !(1..=90).contains(&draft.value) {
                fields.insert(
                    "value".to_string(),
                    "Choose a percentage from 1 to 90.".to_string(),
                );
            }
        }
        "fixed" => {
            if draft.value <= 0 {
                fields.insert("value".to_string(), "Enter an amount above 0.".to_string());
            }
        }
        "free_shipping" => draft.value = 0,
        _ => {}
    }

    if draft.min_subtotal_cents < 0 {
        fields.insert(
            "min_subtotal_cents".to_string(),
            "Enter zero or more.".to_string(),
        );
    }
    if draft.usage_limit < 0 {
        fields.insert("usage_limit".to_string(), "Enter zero or more.".to_string());
    }

    draft.starts_at = draft.starts_at.trim().to_string();
    draft.ends_at = draft.ends_at.trim().to_string();
    let starts_at = if draft.starts_at.is_empty() {
        None
    } else {
        match parse_time(&draft.starts_at) {
            Some(value) => {
                draft.starts_at = format_time(&value);
                Some(value)
            }
            None => {
                fields.insert(
                    "starts_at".to_string(),
                    "Enter an RFC3339 date and time.".to_string(),
                );
                None
            }
        }
    };
    let ends_at = if draft.ends_at.is_empty() {
        None
    } else {
        match parse_time(&draft.ends_at) {
            Some(value) => {
                draft.ends_at = format_time(&value);
                Some(value)
            }
            None => {
                fields.insert(
                    "ends_at".to_string(),
                    "Enter an RFC3339 date and time.".to_string(),
                );
                None
            }
        }
    };
    if let (Some(start), Some(end)) = (starts_at, ends_at)
        && end <= start
    {
        fields.insert(
            "ends_at".to_string(),
            "Choose an end after the start.".to_string(),
        );
    }

    fields
}

fn scan_promotion(row: &Row) -> Result<Promotion, azahar_store::StoreError> {
    let active: i64 = row.get(6)?;
    let starts_at: String = row.get(7)?;
    let ends_at: String = row.get(8)?;
    Ok(Promotion {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        value: row.get(3)?,
        min_subtotal_cents: row.get(4)?,
        code: row.get(5)?,
        active: active != 0,
        starts_at: (!starts_at.is_empty()).then_some(starts_at),
        ends_at: (!ends_at.is_empty()).then_some(ends_at),
        usage_limit: row.get(9)?,
        used_count: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

async fn load_promotion(
    conn: &Connection,
    id: &str,
) -> Result<Option<Promotion>, azahar_store::StoreError> {
    let mut rows = conn
        .query(
            &format!("SELECT {PROMOTION_COLUMNS} FROM storeops_promotions WHERE id = ?"),
            params![id.to_string()],
        )
        .await?;
    match rows.next().await? {
        Some(row) => scan_promotion(&row).map(Some),
        None => Ok(None),
    }
}

async fn promotion_by_code(
    conn: &Connection,
    code: &str,
) -> Result<Option<Promotion>, azahar_store::StoreError> {
    let mut rows = conn
        .query(
            &format!("SELECT {PROMOTION_COLUMNS} FROM storeops_promotions WHERE code = ?"),
            params![code.to_string()],
        )
        .await?;
    match rows.next().await? {
        Some(row) => scan_promotion(&row).map(Some),
        None => Ok(None),
    }
}

fn promotion_not_found() -> ApiProblem {
    problem(404, "not_found", "Promotion not found.")
}

fn code_in_use() -> ApiProblem {
    problem(409, "conflict", "That code is already in use.")
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

fn is_unique_violation(error: &libsql::Error) -> bool {
    error
        .to_string()
        .to_lowercase()
        .contains("unique constraint")
}

/// `GET /api/plugins/storeops/admin/promotions`.
async fn list(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {PROMOTION_COLUMNS} FROM storeops_promotions
                 ORDER BY created_at DESC, id DESC"
            ),
            (),
        )
        .await
        .map_err(|_| internal_error())?;
    let mut promotions = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        promotions.push(scan_promotion(&row).map_err(|_| internal_error())?);
    }
    Ok(json_response(200, &json!({"promotions": promotions})))
}

/// `POST /api/plugins/storeops/admin/promotions`.
async fn create(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: PromotionCreatePayload = helpers::parse_body(&bytes)?;
    let mut draft = PromotionDraft::from_create(payload);
    let fields = validate(&mut draft);
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let now = helpers::now_iso();
    let promotion = Promotion {
        id: new_id("prom"),
        name: draft.name,
        kind: draft.kind,
        value: draft.value,
        min_subtotal_cents: draft.min_subtotal_cents,
        code: draft.code,
        active: draft.active,
        starts_at: (!draft.starts_at.is_empty()).then_some(draft.starts_at),
        ends_at: (!draft.ends_at.is_empty()).then_some(draft.ends_at),
        usage_limit: draft.usage_limit,
        used_count: 0,
        created_at: now.clone(),
        updated_at: now,
    };

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let written = tx
        .conn()
        .execute(
            "INSERT INTO storeops_promotions
                (id, name, kind, value, min_subtotal_cents, code, active, starts_at,
                 ends_at, usage_limit, used_count, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)",
            params![
                promotion.id.clone(),
                promotion.name.clone(),
                promotion.kind.clone(),
                promotion.value,
                promotion.min_subtotal_cents,
                promotion.code.clone(),
                i64::from(promotion.active),
                promotion.starts_at.clone().unwrap_or_default(),
                promotion.ends_at.clone().unwrap_or_default(),
                promotion.usage_limit,
                promotion.created_at.clone(),
                promotion.updated_at.clone(),
            ],
        )
        .await;
    match written {
        Ok(_) => tx.commit().await.map_err(|_| internal_error())?,
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(if is_unique_violation(&error) {
                code_in_use()
            } else {
                internal_error()
            });
        }
    }

    Ok(json_response(201, &json!({"promotion": promotion})))
}

/// `PATCH /api/plugins/storeops/admin/promotions/{id}`.
async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let existing = load_promotion(state.store.conn(), &id)
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(promotion_not_found)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let patch: PromotionPatchPayload = helpers::parse_body(&bytes)?;

    let mut draft = PromotionDraft::from_promotion(&existing);
    draft.apply(&patch);
    let fields = validate(&mut draft);
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let now = helpers::now_iso();
    let promotion = Promotion {
        id: existing.id,
        name: draft.name,
        kind: draft.kind,
        value: draft.value,
        min_subtotal_cents: draft.min_subtotal_cents,
        code: draft.code,
        active: draft.active,
        starts_at: (!draft.starts_at.is_empty()).then_some(draft.starts_at),
        ends_at: (!draft.ends_at.is_empty()).then_some(draft.ends_at),
        usage_limit: draft.usage_limit,
        used_count: existing.used_count,
        created_at: existing.created_at,
        updated_at: now,
    };

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let written = tx
        .conn()
        .execute(
            "UPDATE storeops_promotions SET
                name = ?, kind = ?, value = ?, min_subtotal_cents = ?, code = ?,
                active = ?, starts_at = ?, ends_at = ?, usage_limit = ?, updated_at = ?
             WHERE id = ?",
            params![
                promotion.name.clone(),
                promotion.kind.clone(),
                promotion.value,
                promotion.min_subtotal_cents,
                promotion.code.clone(),
                i64::from(promotion.active),
                promotion.starts_at.clone().unwrap_or_default(),
                promotion.ends_at.clone().unwrap_or_default(),
                promotion.usage_limit,
                promotion.updated_at.clone(),
                promotion.id.clone(),
            ],
        )
        .await;
    match written {
        Ok(0) => {
            let _ = tx.rollback().await;
            return Err(promotion_not_found());
        }
        Ok(_) => tx.commit().await.map_err(|_| internal_error())?,
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(if is_unique_violation(&error) {
                code_in_use()
            } else {
                internal_error()
            });
        }
    }

    Ok(json_response(200, &json!({"promotion": promotion})))
}

/// `DELETE /api/plugins/storeops/admin/promotions/{id}`: a soft delete, so
/// past redemptions keep their promotion row.
async fn deactivate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let existing = match load_promotion(tx.conn(), &id).await {
        Ok(Some(promotion)) => promotion,
        Ok(None) => {
            let _ = tx.rollback().await;
            return Err(promotion_not_found());
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return Err(internal_error());
        }
    };

    let updated_at = helpers::now_iso();
    tx.conn()
        .execute(
            "UPDATE storeops_promotions SET active = 0, updated_at = ? WHERE id = ?",
            params![updated_at.clone(), existing.id.clone()],
        )
        .await
        .map_err(|_| internal_error())?;
    tx.commit().await.map_err(|_| internal_error())?;

    let promotion = Promotion {
        active: false,
        updated_at,
        ..existing
    };
    Ok(json_response(200, &json!({"promotion": promotion})))
}

/// `POST /api/plugins/storeops/coupons/validate`.
///
/// Public and unauthenticated: the response is always 200 with a `valid` flag,
/// so the cart can show the exact refusal without treating it as a failure.
async fn validate_coupon(
    State(state): State<AppState>,
    request: Request,
) -> Result<Response, ApiProblem> {
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: CouponValidatePayload = helpers::parse_body(&bytes)?;
    let code = payload.code.trim().to_ascii_uppercase();
    if code.is_empty() {
        return Err(fields_problem(HashMap::from([(
            "code".to_string(),
            "Enter a coupon code.".to_string(),
        )])));
    }

    let promotion = promotion_by_code(state.store.conn(), &code)
        .await
        .map_err(|_| internal_error())?;
    let Some(promotion) = promotion else {
        return Ok(json_response(
            200,
            &CouponValidation {
                valid: false,
                code,
                discount_cents: 0,
                kind: String::new(),
                message: CouponRefusal::Inactive.message(),
            },
        ));
    };

    let subtotal = payload.subtotal_cents.max(0);
    let shipping = payload.shipping_cents.max(0);
    match discount_for(&promotion.terms(), subtotal, shipping, Utc::now()) {
        Ok(discount_cents) => Ok(json_response(
            200,
            &CouponValidation {
                valid: true,
                code: promotion.code,
                discount_cents,
                kind: promotion.kind.clone(),
                message: success_message(&promotion.kind, promotion.value),
            },
        )),
        Err(refusal) => Ok(json_response(
            200,
            &CouponValidation {
                valid: false,
                code: promotion.code,
                discount_cents: 0,
                kind: promotion.kind,
                message: refusal.message(),
            },
        )),
    }
}

fn success_message(kind: &str, value: i64) -> String {
    match kind {
        "percent" => format!("{value}% off applied."),
        "free_shipping" => "Free shipping applied.".to_string(),
        _ => "Discount applied.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(timestamp: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(timestamp)
            .expect("timestamp")
            .with_timezone(&Utc)
    }

    fn terms(kind: &str, value: i64) -> PromotionTerms {
        PromotionTerms {
            kind: kind.to_string(),
            value,
            min_subtotal_cents: 0,
            active: true,
            starts_at: None,
            ends_at: None,
            usage_limit: 0,
            used_count: 0,
        }
    }

    #[test]
    fn percent_discounts_round_down() {
        let now = at("2026-11-28T12:00:00Z");
        assert_eq!(discount_for(&terms("percent", 10), 1999, 0, now), Ok(199));
        assert_eq!(discount_for(&terms("percent", 90), 100, 0, now), Ok(90));
    }

    #[test]
    fn fixed_discounts_cap_at_the_subtotal() {
        let now = at("2026-11-28T12:00:00Z");
        assert_eq!(discount_for(&terms("fixed", 500), 1200, 0, now), Ok(500));
        assert_eq!(discount_for(&terms("fixed", 500), 300, 0, now), Ok(300));
    }

    #[test]
    fn free_shipping_waives_the_delivery_fee() {
        let now = at("2026-11-28T12:00:00Z");
        assert_eq!(
            discount_for(&terms("free_shipping", 0), 5000, 600, now),
            Ok(600)
        );
        assert_eq!(
            discount_for(&terms("free_shipping", 0), 5000, 0, now),
            Ok(0)
        );
        assert_eq!(
            discount_for(&terms("free_shipping", 0), 5000, -100, now),
            Ok(0)
        );
    }

    #[test]
    fn minimum_subtotal_is_refused() {
        let now = at("2026-11-28T12:00:00Z");
        let mut rule = terms("percent", 10);
        rule.min_subtotal_cents = 1000;
        assert_eq!(
            discount_for(&rule, 999, 0, now),
            Err(CouponRefusal::Minimum {
                min_subtotal_cents: 1000
            })
        );
        assert_eq!(discount_for(&rule, 1000, 0, now), Ok(100));
    }

    #[test]
    fn expired_and_not_started_windows_are_refused() {
        let now = at("2026-11-28T12:00:00Z");
        let mut expired = terms("percent", 10);
        expired.ends_at = Some(at("2026-11-01T00:00:00Z"));
        assert_eq!(
            discount_for(&expired, 1000, 0, now),
            Err(CouponRefusal::Expired)
        );

        let mut early = terms("percent", 10);
        early.starts_at = Some(at("2026-12-01T00:00:00Z"));
        assert_eq!(
            discount_for(&early, 1000, 0, now),
            Err(CouponRefusal::NotStarted)
        );
    }

    #[test]
    fn usage_limit_and_inactive_flag_are_refused() {
        let now = at("2026-11-28T12:00:00Z");
        let mut limited = terms("fixed", 100);
        limited.usage_limit = 2;
        limited.used_count = 2;
        assert_eq!(
            discount_for(&limited, 1000, 0, now),
            Err(CouponRefusal::UsageLimit)
        );

        let mut inactive = terms("fixed", 100);
        inactive.active = false;
        assert_eq!(
            discount_for(&inactive, 1000, 0, now),
            Err(CouponRefusal::Inactive)
        );
    }

    #[test]
    fn validation_normalises_the_code_and_rejects_bad_shapes() {
        let mut draft = PromotionDraft::from_create(PromotionCreatePayload {
            name: "  Winter sale ".to_string(),
            kind: "PERCENT".to_string(),
            value: 15,
            min_subtotal_cents: 0,
            code: " winter-15 ".to_string(),
            active: None,
            starts_at: String::new(),
            ends_at: String::new(),
            usage_limit: 0,
        });
        assert!(validate(&mut draft).is_empty());
        assert_eq!(draft.name, "Winter sale");
        assert_eq!(draft.kind, "percent");
        assert_eq!(draft.code, "WINTER-15");
        assert!(draft.active);

        let mut bad = PromotionDraft::from_create(PromotionCreatePayload {
            kind: "percent".to_string(),
            value: 91,
            code: "a+b".to_string(),
            ..PromotionCreatePayload::default()
        });
        let fields = validate(&mut bad);
        assert!(fields.contains_key("name"));
        assert!(fields.contains_key("code"));
        assert!(fields.contains_key("value"));
    }

    #[test]
    fn date_windows_must_parse_and_end_after_start() {
        let mut draft = PromotionDraft::from_create(PromotionCreatePayload {
            name: "Sale".to_string(),
            kind: "fixed".to_string(),
            value: 100,
            code: "SALE".to_string(),
            starts_at: "2026-12-01T00:00:00Z".to_string(),
            ends_at: "2026-11-01T00:00:00Z".to_string(),
            ..PromotionCreatePayload::default()
        });
        let fields = validate(&mut draft);
        assert_eq!(
            fields.get("ends_at").map(String::as_str),
            Some("Choose an end after the start.")
        );

        draft.ends_at = "not a date".to_string();
        let fields = validate(&mut draft);
        assert_eq!(
            fields.get("ends_at").map(String::as_str),
            Some("Enter an RFC3339 date and time.")
        );
    }
}
