//! COD confirmation queue, per-order confirmation and duplicate-risk scoring.
//!
//! A confirmation row is created lazily: an order nobody has touched reads as
//! `pending` with a zero score from the queue, and the detail and risk routes
//! insert the row before they write to it.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{AuditEntry, Order, StoreError, format_time, format_time_or_zero};
use chrono::{Duration, Utc};
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::helpers::{body_bytes, ensure_plugin, parse_body, staff_user};

/// The four confirmation states a staff member can set.
pub const COD_STATUSES: [&str; 4] = ["pending", "confirmed", "refused", "unreachable"];

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

const CONFIRMATION_COLUMNS: &str = "order_id, status, attempts, risk_score, risk_flags,
    note, confirmed_by, confirmed_at, created_at, updated_at";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/storeops/admin/cod/queue", get(queue))
        .route(
            "/api/plugins/storeops/admin/cod/orders/{id}",
            get(order_detail).patch(confirm),
        )
        .route(
            "/api/plugins/storeops/admin/cod/orders/{id}/risk",
            post(risk),
        )
}

fn order_not_found() -> ApiProblem {
    problem(404, "not_found", "Order not found.")
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

fn decode_flags(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn encode_flags(flags: &[String]) -> String {
    serde_json::to_string(flags).unwrap_or_else(|_| "[]".to_string())
}

fn limit_from_query(raw: Option<&String>) -> Result<i64, ApiProblem> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_LIMIT);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(DEFAULT_LIMIT);
    }
    match raw.parse::<i64>() {
        Ok(value) if (1..=MAX_LIMIT).contains(&value) => Ok(value),
        _ => Err(fields_problem(HashMap::from([(
            "limit".to_string(),
            "Choose a limit from 1 to 200.".to_string(),
        )]))),
    }
}

fn order_json(order: &Order) -> serde_json::Value {
    json!({
        "id": order.id,
        "number": order.number,
        "name": order.name,
        "phone": order.phone,
        "address": order.address,
        "city": order.city,
        "wilaya_name": order.wilaya_name,
        "commune_name": order.commune_name,
        "total_cents": order.total_cents,
        "status": order.status,
        "created_at": format_time_or_zero(order.created_at.as_ref()),
    })
}

#[derive(Debug, Clone, Serialize)]
struct QueueRow {
    id: String,
    number: String,
    name: String,
    phone: String,
    wilaya_name: String,
    commune_name: String,
    total_cents: i64,
    created_at: String,
    status: String,
    risk_score: i64,
    risk_flags: Vec<String>,
}

fn scan_queue_row(row: &Row) -> Result<QueueRow, ApiProblem> {
    let risk_flags: String = row.get(10).map_err(|_| internal_error())?;
    Ok(QueueRow {
        id: row.get(0).map_err(|_| internal_error())?,
        number: row.get(1).map_err(|_| internal_error())?,
        name: row.get(2).map_err(|_| internal_error())?,
        phone: row.get(3).map_err(|_| internal_error())?,
        wilaya_name: row.get(4).map_err(|_| internal_error())?,
        commune_name: row.get(5).map_err(|_| internal_error())?,
        total_cents: row.get(6).map_err(|_| internal_error())?,
        created_at: row.get(7).map_err(|_| internal_error())?,
        status: row.get(8).map_err(|_| internal_error())?,
        risk_score: row.get(9).map_err(|_| internal_error())?,
        risk_flags: decode_flags(&risk_flags),
    })
}

#[derive(Debug, Clone, Serialize)]
struct Confirmation {
    order_id: String,
    status: String,
    attempts: i64,
    risk_score: i64,
    risk_flags: Vec<String>,
    note: String,
    confirmed_by: Option<String>,
    confirmed_at: String,
    created_at: String,
    updated_at: String,
}

fn scan_confirmation(row: &Row) -> Result<Confirmation, ApiProblem> {
    let risk_flags: String = row.get(4).map_err(|_| internal_error())?;
    Ok(Confirmation {
        order_id: row.get(0).map_err(|_| internal_error())?,
        status: row.get(1).map_err(|_| internal_error())?,
        attempts: row.get(2).map_err(|_| internal_error())?,
        risk_score: row.get(3).map_err(|_| internal_error())?,
        risk_flags: decode_flags(&risk_flags),
        note: row.get(5).map_err(|_| internal_error())?,
        confirmed_by: row.get(6).map_err(|_| internal_error())?,
        confirmed_at: row.get(7).map_err(|_| internal_error())?,
        created_at: row.get(8).map_err(|_| internal_error())?,
        updated_at: row.get(9).map_err(|_| internal_error())?,
    })
}

async fn load_confirmation(
    conn: &Connection,
    order_id: &str,
) -> Result<Option<Confirmation>, ApiProblem> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {CONFIRMATION_COLUMNS} FROM storeops_cod_confirmations WHERE order_id = ?"
            ),
            params![order_id],
        )
        .await
        .map_err(|_| internal_error())?;
    match rows.next().await.map_err(|_| internal_error())? {
        Some(row) => Ok(Some(scan_confirmation(&row)?)),
        None => Ok(None),
    }
}

async fn ensure_confirmation(state: &AppState, order_id: &str) -> Result<Confirmation, ApiProblem> {
    if let Some(confirmation) = load_confirmation(state.store.conn(), order_id).await? {
        return Ok(confirmation);
    }
    let now = format_time(&Utc::now());
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    tx.conn()
        .execute(
            "INSERT INTO storeops_cod_confirmations
             (order_id, status, attempts, risk_score, risk_flags, note,
              confirmed_by, confirmed_at, created_at, updated_at)
             VALUES (?, 'pending', 0, 0, '[]', '', NULL, '', ?, ?)
             ON CONFLICT(order_id) DO NOTHING",
            params![order_id, now.clone(), now],
        )
        .await
        .map_err(|_| internal_error())?;
    tx.commit().await.map_err(|_| internal_error())?;
    load_confirmation(state.store.conn(), order_id)
        .await?
        .ok_or_else(internal_error)
}

async fn order_for(state: &AppState, id: &str) -> Result<Order, ApiProblem> {
    state
        .store
        .order_by_id(id)
        .await
        .map_err(|error| match error {
            StoreError::NotFound => order_not_found(),
            _ => internal_error(),
        })
}

/// `GET /api/plugins/storeops/admin/cod/queue`.
async fn queue(
    State(state): State<AppState>,
    session_user: SessionUser,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let status = query
        .get("status")
        .map(|raw| raw.trim().to_string())
        .unwrap_or_default();
    if !status.is_empty() && !COD_STATUSES.contains(&status.as_str()) {
        return Err(fields_problem(HashMap::from([(
            "status".to_string(),
            "Choose pending, confirmed, refused or unreachable.".to_string(),
        )])));
    }
    let limit = limit_from_query(query.get("limit"))?;

    let mut sql = String::from(
        "SELECT o.id, o.number, o.name, o.phone, o.wilaya_name, o.commune_name,
                o.total_cents, o.created_at, COALESCE(c.status, 'pending'),
                COALESCE(c.risk_score, 0), COALESCE(c.risk_flags, '[]')
         FROM orders o
         LEFT JOIN storeops_cod_confirmations c ON c.order_id = o.id",
    );
    let mut args: Vec<libsql::Value> = Vec::new();
    if !status.is_empty() {
        sql.push_str(" WHERE COALESCE(c.status, 'pending') = ?");
        args.push(status.into());
    }
    sql.push_str(" ORDER BY o.created_at DESC, o.id DESC LIMIT ?");
    args.push(limit.into());

    let mut rows = state
        .store
        .conn()
        .query(&sql, libsql::params_from_iter(args))
        .await
        .map_err(|_| internal_error())?;
    let mut orders = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        orders.push(scan_queue_row(&row)?);
    }
    Ok(json_response(200, &json!({ "orders": orders })))
}

/// `GET /api/plugins/storeops/admin/cod/orders/{id}`.
async fn order_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let order = order_for(&state, &id).await?;
    let confirmation = ensure_confirmation(&state, &order.id).await?;
    Ok(json_response(
        200,
        &json!({ "order": order_json(&order), "confirmation": confirmation }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfirmRequest {
    status: String,
    note: String,
}

/// `PATCH /api/plugins/storeops/admin/cod/orders/{id}`.
async fn confirm(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let current = staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let bytes = body_bytes(request, BODY_LIMIT).await?;
    let payload: ConfirmRequest = parse_body(&bytes)?;
    let status = payload.status.trim();
    if !COD_STATUSES.contains(&status) {
        return Err(fields_problem(HashMap::from([(
            "status".to_string(),
            "Choose pending, confirmed, refused or unreachable.".to_string(),
        )])));
    }
    let note = payload.note.trim().to_string();
    let order = order_for(&state, &id).await?;

    let now = Utc::now();
    let confirmed = status == "confirmed" || status == "refused";
    let (confirmed_by, confirmed_at): (Option<String>, String) = if confirmed {
        (Some(current.id.clone()), format_time(&now))
    } else {
        (None, String::new())
    };
    let detail = serde_json::to_string(&json!({ "status": status, "note": note }))
        .unwrap_or_else(|_| "{}".to_string());

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let written = tx
        .conn()
        .execute(
            "INSERT INTO storeops_cod_confirmations
             (order_id, status, attempts, risk_score, risk_flags, note,
              confirmed_by, confirmed_at, created_at, updated_at)
             VALUES (?, ?, 1, 0, '[]', ?, ?, ?, ?, ?)
             ON CONFLICT(order_id) DO UPDATE SET
               status = excluded.status,
               attempts = storeops_cod_confirmations.attempts + 1,
               note = excluded.note,
               confirmed_by = CASE WHEN excluded.status IN ('confirmed', 'refused')
                                   THEN excluded.confirmed_by
                                   ELSE storeops_cod_confirmations.confirmed_by END,
               confirmed_at = CASE WHEN excluded.status IN ('confirmed', 'refused')
                                   THEN excluded.confirmed_at
                                   ELSE storeops_cod_confirmations.confirmed_at END,
               updated_at = excluded.updated_at",
            params![
                order.id.clone(),
                status,
                note,
                confirmed_by,
                confirmed_at,
                format_time(&now),
                format_time(&now)
            ],
        )
        .await;
    if written.is_err() {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }
    let audited = state
        .store
        .insert_audit(
            tx.conn(),
            &AuditEntry {
                id: new_id("aud"),
                actor_user_id: current.id.clone(),
                action: "cod.confirm".to_string(),
                entity_type: "order".to_string(),
                entity_id: order.id.clone(),
                detail,
                created_at: Some(now),
            },
        )
        .await;
    if audited.is_err() {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }
    if tx.commit().await.is_err() {
        return Err(internal_error());
    }

    let confirmation = load_confirmation(state.store.conn(), &order.id)
        .await?
        .ok_or_else(internal_error)?;
    Ok(json_response(200, &json!({ "confirmation": confirmation })))
}

/// How many other orders share this order's phone or address.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RiskSignals {
    /// Orders with the same phone created in the last 30 days.
    pub recent_phone_orders: i64,
    /// Cancelled orders with the same phone, any age.
    pub cancelled_phone_orders: i64,
    /// Orders with the same non-empty address.
    pub shared_address_orders: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskAssessment {
    pub score: i64,
    pub flags: Vec<String>,
}

const RECENT_PHONE_WEIGHT: i64 = 25;
const CANCELLED_PHONE_WEIGHT: i64 = 20;
const SHARED_ADDRESS_WEIGHT: i64 = 10;
const SIGNAL_CAP: i64 = 2;
const MAX_RISK_SCORE: i64 = 100;

/// Turns duplicate-order counts into a 0-100 score and its flags.
///
/// Each signal scores for at most two matching orders, so one bad customer
/// cannot push a first-time address match to the top of the queue on volume
/// alone. Negative counts are treated as zero.
#[must_use]
pub fn assess_risk(signals: RiskSignals) -> RiskAssessment {
    let mut score = 0;
    let mut flags = Vec::new();

    let recent = signals.recent_phone_orders.clamp(0, SIGNAL_CAP);
    if recent > 0 {
        flags.push("duplicate_phone".to_string());
        score += recent * RECENT_PHONE_WEIGHT;
    }
    let cancelled = signals.cancelled_phone_orders.clamp(0, SIGNAL_CAP);
    if cancelled > 0 {
        flags.push("cancelled_phone".to_string());
        score += cancelled * CANCELLED_PHONE_WEIGHT;
    }
    let address = signals.shared_address_orders.clamp(0, SIGNAL_CAP);
    if address > 0 {
        flags.push("shared_address".to_string());
        score += address * SHARED_ADDRESS_WEIGHT;
    }

    RiskAssessment {
        score: score.min(MAX_RISK_SCORE),
        flags,
    }
}

/// `POST /api/plugins/storeops/admin/cod/orders/{id}/risk`.
async fn risk(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let order = order_for(&state, &id).await?;
    let cutoff = format_time(&(Utc::now() - Duration::days(30)));
    let mut rows = state
        .store
        .conn()
        .query(
            "SELECT
               (SELECT COUNT(*) FROM orders
                 WHERE phone = ? AND id <> ? AND created_at >= ?),
               (SELECT COUNT(*) FROM orders
                 WHERE phone = ? AND id <> ? AND status = 'cancelled'),
               (SELECT COUNT(*) FROM orders
                 WHERE address = ? AND address <> '' AND id <> ?)",
            params![
                order.phone.clone(),
                order.id.clone(),
                cutoff,
                order.phone.clone(),
                order.id.clone(),
                order.address.clone(),
                order.id.clone()
            ],
        )
        .await
        .map_err(|_| internal_error())?;
    let row = rows
        .next()
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(internal_error)?;
    let signals = RiskSignals {
        recent_phone_orders: row.get(0).map_err(|_| internal_error())?,
        cancelled_phone_orders: row.get(1).map_err(|_| internal_error())?,
        shared_address_orders: row.get(2).map_err(|_| internal_error())?,
    };
    let assessment = assess_risk(signals);

    let now = format_time(&Utc::now());
    let flags = encode_flags(&assessment.flags);
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let written = tx
        .conn()
        .execute(
            "INSERT INTO storeops_cod_confirmations
             (order_id, status, attempts, risk_score, risk_flags, note,
              confirmed_by, confirmed_at, created_at, updated_at)
             VALUES (?, 'pending', 0, ?, ?, '', NULL, '', ?, ?)
             ON CONFLICT(order_id) DO UPDATE SET
               risk_score = excluded.risk_score,
               risk_flags = excluded.risk_flags,
               updated_at = excluded.updated_at",
            params![order.id.clone(), assessment.score, flags, now.clone(), now],
        )
        .await;
    if written.is_err() {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }
    if tx.commit().await.is_err() {
        return Err(internal_error());
    }

    Ok(json_response(
        200,
        &json!({
            "risk_score": assessment.score,
            "risk_flags": assessment.flags,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_order_scores_zero() {
        let assessment = assess_risk(RiskSignals::default());
        assert_eq!(assessment.score, 0);
        assert!(assessment.flags.is_empty());
    }

    #[test]
    fn duplicate_phone_raises_a_flag_and_the_score() {
        let assessment = assess_risk(RiskSignals {
            recent_phone_orders: 1,
            ..RiskSignals::default()
        });
        assert_eq!(assessment.score, 25);
        assert_eq!(assessment.flags, vec!["duplicate_phone"]);
    }

    #[test]
    fn cancelled_orders_and_shared_addresses_stack() {
        let assessment = assess_risk(RiskSignals {
            recent_phone_orders: 1,
            cancelled_phone_orders: 1,
            shared_address_orders: 1,
        });
        assert_eq!(assessment.score, 55);
        assert_eq!(
            assessment.flags,
            vec!["duplicate_phone", "cancelled_phone", "shared_address"]
        );
    }

    #[test]
    fn each_signal_is_capped_so_volume_alone_cannot_saturate() {
        let assessment = assess_risk(RiskSignals {
            recent_phone_orders: 2,
            cancelled_phone_orders: 2,
            shared_address_orders: 2,
        });
        assert_eq!(assessment.score, 100);
        assert_eq!(assessment.flags.len(), 3);
    }

    #[test]
    fn a_flood_of_one_signal_stops_at_its_cap() {
        let assessment = assess_risk(RiskSignals {
            recent_phone_orders: 40,
            ..RiskSignals::default()
        });
        assert_eq!(assessment.score, 50);
        assert_eq!(assessment.flags, vec!["duplicate_phone"]);
    }

    #[test]
    fn negative_counts_are_ignored() {
        let assessment = assess_risk(RiskSignals {
            recent_phone_orders: -3,
            cancelled_phone_orders: -1,
            shared_address_orders: -9,
        });
        assert_eq!(assessment.score, 0);
        assert!(assessment.flags.is_empty());
    }

    #[test]
    fn flags_round_trip_through_the_stored_json() {
        let flags = vec!["duplicate_phone".to_string(), "shared_address".to_string()];
        assert_eq!(decode_flags(&encode_flags(&flags)), flags);
        assert!(decode_flags("not json").is_empty());
    }
}
