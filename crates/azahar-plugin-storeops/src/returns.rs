//! Return requests: staff list, detail, creation and status changes, plus the
//! signed-in customer's own returns.
//!
//! A return is created with its lines in one write transaction. Stock only
//! moves when a return reaches `restocked`, and only from `received`, so the
//! ledger cannot be incremented twice by replaying the last transition. Each
//! line is checked against what is still returnable for that order item, and a
//! refund pays the discounted line value rather than the list price.

use std::collections::{HashMap, HashSet};

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::response::Response;
use axum::routing::get;
use azahar_httpapi::AppState;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{AuditEntry, StoreError, format_time};
use chrono::Utc;
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::helpers::{body_bytes, current_user, ensure_plugin, parse_body, staff_user};

/// Every status a return can hold.
pub const RETURN_STATUSES: [&str; 7] = [
    "requested",
    "approved",
    "rejected",
    "cancelled",
    "in_transit",
    "received",
    "restocked",
];

const RETURN_COLUMNS: &str = "r.id, r.order_id, o.number, r.status, r.reason,
    r.resolution, r.refund_cents, r.note, r.created_at, r.updated_at";

const ITEM_COLUMNS: &str = "id, return_id, order_item_id, product_id, quantity, restock";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/plugins/storeops/admin/returns",
            get(list).post(create),
        )
        .route(
            "/api/plugins/storeops/admin/returns/{id}",
            get(detail).patch(update),
        )
        .route("/api/account/returns", get(account_list))
}

/// Whether `to` is a legal next status for `from`.
///
/// The graph is deliberately one-way: a rejected or cancelled return is final,
/// and only a received return can restock.
#[must_use]
pub fn transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("requested", "approved")
            | ("requested", "rejected")
            | ("requested", "cancelled")
            | ("approved", "in_transit")
            | ("approved", "cancelled")
            | ("in_transit", "received")
            | ("in_transit", "cancelled")
            | ("received", "restocked")
    )
}

fn return_not_found() -> ApiProblem {
    problem(404, "not_found", "Return not found.")
}

fn order_not_found() -> ApiProblem {
    problem(404, "not_found", "Order not found.")
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

fn status_problem(message: String) -> ApiProblem {
    fields_problem(HashMap::from([("status".to_string(), message)]))
}

#[derive(Debug, Clone, Serialize)]
struct ReturnRow {
    id: String,
    order_id: String,
    order_number: String,
    status: String,
    reason: String,
    resolution: String,
    refund_cents: i64,
    note: String,
    item_count: i64,
    created_at: String,
    updated_at: String,
}

fn scan_return(row: &Row) -> Result<ReturnRow, ApiProblem> {
    Ok(ReturnRow {
        id: row.get(0).map_err(|_| internal_error())?,
        order_id: row.get(1).map_err(|_| internal_error())?,
        order_number: row.get(2).map_err(|_| internal_error())?,
        status: row.get(3).map_err(|_| internal_error())?,
        reason: row.get(4).map_err(|_| internal_error())?,
        resolution: row.get(5).map_err(|_| internal_error())?,
        refund_cents: row.get(6).map_err(|_| internal_error())?,
        note: row.get(7).map_err(|_| internal_error())?,
        created_at: row.get(8).map_err(|_| internal_error())?,
        updated_at: row.get(9).map_err(|_| internal_error())?,
        item_count: row.get(10).map_err(|_| internal_error())?,
    })
}

#[derive(Debug, Clone, Serialize)]
struct ReturnItemRow {
    id: String,
    return_id: String,
    order_item_id: String,
    product_id: String,
    quantity: i64,
    restock: bool,
}

fn scan_return_item(row: &Row) -> Result<ReturnItemRow, ApiProblem> {
    let restock: i64 = row.get(5).map_err(|_| internal_error())?;
    Ok(ReturnItemRow {
        id: row.get(0).map_err(|_| internal_error())?,
        return_id: row.get(1).map_err(|_| internal_error())?,
        order_item_id: row.get(2).map_err(|_| internal_error())?,
        product_id: row.get(3).map_err(|_| internal_error())?,
        quantity: row.get(4).map_err(|_| internal_error())?,
        restock: restock != 0,
    })
}

async fn load_return(conn: &Connection, id: &str) -> Result<Option<ReturnRow>, ApiProblem> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {RETURN_COLUMNS},
                        (SELECT COUNT(*) FROM storeops_return_items ri
                          WHERE ri.return_id = r.id)
                 FROM storeops_returns r
                 JOIN orders o ON o.id = r.order_id
                 WHERE r.id = ?"
            ),
            params![id],
        )
        .await
        .map_err(|_| internal_error())?;
    match rows.next().await.map_err(|_| internal_error())? {
        Some(row) => Ok(Some(scan_return(&row)?)),
        None => Ok(None),
    }
}

async fn load_return_items(
    conn: &Connection,
    return_id: &str,
) -> Result<Vec<ReturnItemRow>, ApiProblem> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {ITEM_COLUMNS} FROM storeops_return_items
                 WHERE return_id = ? ORDER BY rowid"
            ),
            params![return_id],
        )
        .await
        .map_err(|_| internal_error())?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        items.push(scan_return_item(&row)?);
    }
    Ok(items)
}

/// `GET /api/plugins/storeops/admin/returns?status=`.
async fn list(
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
    if !status.is_empty() && !RETURN_STATUSES.contains(&status.as_str()) {
        return Err(status_problem("Choose a known return status.".to_string()));
    }

    let mut sql = format!(
        "SELECT {RETURN_COLUMNS},
                (SELECT COUNT(*) FROM storeops_return_items ri WHERE ri.return_id = r.id)
         FROM storeops_returns r
         JOIN orders o ON o.id = r.order_id"
    );
    let mut args: Vec<libsql::Value> = Vec::new();
    if !status.is_empty() {
        sql.push_str(" WHERE r.status = ?");
        args.push(status.into());
    }
    sql.push_str(" ORDER BY r.created_at DESC, r.id DESC");

    let mut rows = state
        .store
        .conn()
        .query(&sql, libsql::params_from_iter(args))
        .await
        .map_err(|_| internal_error())?;
    let mut returns = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        returns.push(scan_return(&row)?);
    }
    Ok(json_response(200, &json!({ "returns": returns })))
}

/// `GET /api/plugins/storeops/admin/returns/{id}`.
async fn detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let conn = state.store.conn();
    let found = load_return(conn, &id).await?.ok_or_else(return_not_found)?;
    let items = load_return_items(conn, &id).await?;
    Ok(json_response(
        200,
        &json!({ "return": found, "items": items }),
    ))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReturnItemInput {
    order_item_id: String,
    quantity: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateRequest {
    order_id: String,
    reason: String,
    resolution: String,
    note: String,
    items: Vec<ReturnItemInput>,
}

/// One validated return line, copied from the order so the product id survives
/// an order edit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReturnLine {
    order_item_id: String,
    product_id: String,
    unit_price_cents: i64,
    quantity: i64,
}

impl ReturnLine {
    fn total_cents(&self) -> i64 {
        self.unit_price_cents.saturating_mul(self.quantity)
    }
}

/// The net refund for the returned lines once the order-level discount is
/// spread across them.
///
/// Each returned line carries `discount * line / subtotal` of the discount, so
/// a partial return refunds the discounted price of what came back. The result
/// is capped at the goods actually paid for (`subtotal - discount`), never at
/// the shipping fee, and never goes negative.
pub fn prorated_refund(lines: &[i64], subtotal_cents: i64, discount_cents: i64) -> i64 {
    let subtotal = subtotal_cents.max(0);
    if subtotal == 0 {
        return 0;
    }
    let returned = lines
        .iter()
        .map(|line| (*line).max(0))
        .fold(0_i64, i64::saturating_add)
        .min(subtotal);
    let discount = discount_cents.clamp(0, subtotal);
    let share = discount.saturating_mul(returned) / subtotal;
    returned.saturating_sub(share).clamp(0, subtotal - discount)
}

/// Ordered and already-returned quantities for one order item. Read under the
/// caller's write lock so the two numbers cannot drift between them.
///
/// Cancelled and rejected returns release their quantities.
async fn returnable_quantities(
    conn: &Connection,
    order_item_id: &str,
) -> Result<(i64, i64), ApiProblem> {
    let mut rows = conn
        .query(
            "SELECT oi.quantity,
                    COALESCE((SELECT SUM(ri.quantity)
                                FROM storeops_return_items ri
                                JOIN storeops_returns r ON r.id = ri.return_id
                               WHERE ri.order_item_id = oi.id
                                 AND r.status NOT IN ('cancelled', 'rejected')), 0)
               FROM order_items oi
              WHERE oi.id = ?",
            params![order_item_id],
        )
        .await
        .map_err(|_| internal_error())?;
    let Some(row) = rows.next().await.map_err(|_| internal_error())? else {
        return Err(internal_error());
    };
    let ordered: i64 = row.get(0).map_err(|_| internal_error())?;
    let already_returned: i64 = row.get(1).map_err(|_| internal_error())?;
    Ok((ordered, already_returned))
}

/// `POST /api/plugins/storeops/admin/returns`.
async fn create(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let current = staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let bytes = body_bytes(request, BODY_LIMIT).await?;
    let payload: CreateRequest = parse_body(&bytes)?;

    let order_id = payload.order_id.trim();
    if order_id.is_empty() {
        return Err(fields_problem(HashMap::from([(
            "order_id".to_string(),
            "Choose an order.".to_string(),
        )])));
    }
    let order = state
        .store
        .order_by_id(order_id)
        .await
        .map_err(|error| match error {
            StoreError::NotFound => order_not_found(),
            _ => internal_error(),
        })?;
    let ordered: HashMap<String, azahar_store::OrderItem> = state
        .store
        .order_items(&order.id)
        .await
        .map_err(|_| internal_error())?
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();

    let mut fields = HashMap::new();
    let mut seen = HashSet::new();
    let mut lines = Vec::with_capacity(payload.items.len());
    if payload.items.is_empty() {
        fields.insert("items".to_string(), "Add at least one item.".to_string());
    }
    for (index, input) in payload.items.iter().enumerate() {
        let order_item_id = input.order_item_id.trim();
        let Some(order_item) = ordered.get(order_item_id) else {
            fields.insert(
                format!("items[{index}].order_item_id"),
                "This item is not on the order.".to_string(),
            );
            continue;
        };
        if !seen.insert(order_item_id.to_string()) {
            fields.insert(
                format!("items[{index}].order_item_id"),
                "This item is already on the return.".to_string(),
            );
            continue;
        }
        if input.quantity < 1 {
            fields.insert(
                format!("items[{index}].quantity"),
                "Choose at least one.".to_string(),
            );
            continue;
        }
        if input.quantity > i64::from(order_item.quantity) {
            fields.insert(
                format!("items[{index}].quantity"),
                format!("The order has {} of this item.", order_item.quantity),
            );
            continue;
        }
        lines.push(ReturnLine {
            order_item_id: order_item.id.clone(),
            product_id: order_item.product_id.clone(),
            unit_price_cents: order_item.unit_price_cents,
            quantity: input.quantity,
        });
    }
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let reason = payload.reason.trim().to_string();
    let resolution = if payload.resolution.trim().is_empty() {
        "refund".to_string()
    } else {
        payload.resolution.trim().to_string()
    };
    let note = payload.note.trim().to_string();
    let refund_cents = if resolution == "refund" {
        let line_values: Vec<i64> = lines.iter().map(ReturnLine::total_cents).collect();
        prorated_refund(&line_values, order.subtotal_cents, order.discount_cents)
    } else {
        0
    };

    let return_id = new_id("ret");
    let now = Utc::now();
    let now_text = format_time(&now);
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    // Read the ordered and already-returned quantities under the write lock so
    // two concurrent requests cannot each return the last unit.
    let mut over_returned = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let (ordered_quantity, already_returned) =
            returnable_quantities(tx.conn(), &line.order_item_id).await?;
        if already_returned.saturating_add(line.quantity) > ordered_quantity {
            let remaining = ordered_quantity.saturating_sub(already_returned).max(0);
            let message = if remaining == 0 {
                "This item has already been returned.".to_string()
            } else {
                format!("Only {remaining} of this item can still be returned.")
            };
            over_returned.insert(format!("items[{index}].quantity"), message);
        }
    }
    if !over_returned.is_empty() {
        let _ = tx.rollback().await;
        return Err(fields_problem(over_returned));
    }
    tx.conn()
        .execute(
            "INSERT INTO storeops_returns
             (id, order_id, status, reason, resolution, refund_cents, note,
              created_by, created_at, updated_at)
             VALUES (?, ?, 'requested', ?, ?, ?, ?, ?, ?, ?)",
            params![
                return_id.clone(),
                order.id.clone(),
                reason,
                resolution,
                refund_cents,
                note,
                current.id.clone(),
                now_text.clone(),
                now_text
            ],
        )
        .await
        .map_err(|_| internal_error())?;
    for line in &lines {
        tx.conn()
            .execute(
                "INSERT INTO storeops_return_items
                 (id, return_id, order_item_id, product_id, quantity, restock)
                 VALUES (?, ?, ?, ?, ?, 1)",
                params![
                    new_id("rni"),
                    return_id.clone(),
                    line.order_item_id.clone(),
                    line.product_id.clone(),
                    line.quantity
                ],
            )
            .await
            .map_err(|_| internal_error())?;
    }
    tx.commit().await.map_err(|_| internal_error())?;

    let conn = state.store.conn();
    let created = load_return(conn, &return_id)
        .await?
        .ok_or_else(internal_error)?;
    let items = load_return_items(conn, &return_id).await?;
    Ok(json_response(
        201,
        &json!({ "return": created, "items": items }),
    ))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct UpdateRequest {
    status: String,
    note: String,
}

/// `PATCH /api/plugins/storeops/admin/returns/{id}`.
async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let current = staff_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let bytes = body_bytes(request, BODY_LIMIT).await?;
    let payload: UpdateRequest = parse_body(&bytes)?;
    let to = payload.status.trim().to_string();
    if !RETURN_STATUSES.contains(&to.as_str()) {
        return Err(status_problem("Choose a known return status.".to_string()));
    }

    let now = Utc::now();
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    // Read inside the write lock so two requests cannot both observe
    // `received` and restock the same items.
    let existing = load_return(tx.conn(), &id)
        .await?
        .ok_or_else(return_not_found)?;
    if !transition_allowed(&existing.status, &to) {
        return Err(status_problem(format!(
            "A {} return cannot move to {}.",
            existing.status, to
        )));
    }
    let note = if payload.note.trim().is_empty() {
        existing.note.clone()
    } else {
        payload.note.trim().to_string()
    };

    tx.conn()
        .execute(
            "UPDATE storeops_returns
             SET status = ?, note = ?, updated_at = ?
             WHERE id = ?",
            params![to.clone(), note.clone(), format_time(&now), id.clone()],
        )
        .await
        .map_err(|_| internal_error())?;

    if to == "restocked" && existing.status != "restocked" {
        for item in load_return_items(tx.conn(), &id).await? {
            if !item.restock {
                continue;
            }
            let quantity = i32::try_from(item.quantity).unwrap_or(i32::MAX);
            state
                .store
                .increment_stock(tx.conn(), &item.product_id, quantity)
                .await
                .map_err(|_| internal_error())?;
        }
    }

    state
        .store
        .insert_audit(
            tx.conn(),
            &AuditEntry {
                id: new_id("aud"),
                actor_user_id: current.id.clone(),
                action: "return.status".to_string(),
                entity_type: "return".to_string(),
                entity_id: id.clone(),
                detail: serde_json::to_string(&json!({
                    "from": existing.status,
                    "to": to,
                }))
                .unwrap_or_else(|_| "{}".to_string()),
                created_at: Some(now),
            },
        )
        .await
        .map_err(|_| internal_error())?;
    tx.commit().await.map_err(|_| internal_error())?;

    let conn = state.store.conn();
    let updated = load_return(conn, &id).await?.ok_or_else(internal_error)?;
    let items = load_return_items(conn, &id).await?;
    Ok(json_response(
        200,
        &json!({ "return": updated, "items": items }),
    ))
}

/// `GET /api/account/returns`: the signed-in customer's own returns.
async fn account_list(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let current = current_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {RETURN_COLUMNS},
                        (SELECT COUNT(*) FROM storeops_return_items ri
                          WHERE ri.return_id = r.id)
                 FROM storeops_returns r
                 JOIN orders o ON o.id = r.order_id
                 WHERE o.user_id = ?
                 ORDER BY r.created_at DESC, r.id DESC"
            ),
            params![current.id],
        )
        .await
        .map_err(|_| internal_error())?;
    let mut returns = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        returns.push(scan_return(&row)?);
    }
    Ok(json_response(200, &json!({ "returns": returns })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_return_refunds_the_discounted_total() {
        assert_eq!(prorated_refund(&[6000, 4000], 10_000, 1_500), 8_500);
    }

    #[test]
    fn without_a_discount_each_line_refunds_its_value() {
        assert_eq!(prorated_refund(&[2500], 10_000, 0), 2500);
    }

    #[test]
    fn a_partial_return_refunds_only_its_share_of_the_discount() {
        assert_eq!(prorated_refund(&[2500], 10_000, 1_000), 2250);
    }

    #[test]
    fn a_zero_subtotal_refunds_nothing() {
        assert_eq!(prorated_refund(&[1200], 0, 0), 0);
        assert_eq!(prorated_refund(&[], 0, 500), 0);
    }

    #[test]
    fn refunds_never_exceed_the_goods_paid_for() {
        assert_eq!(prorated_refund(&[20_000], 10_000, 1_000), 9_000);
    }

    #[test]
    fn the_requested_step_opens_three_ways() {
        for to in ["approved", "rejected", "cancelled"] {
            assert!(transition_allowed("requested", to), "requested -> {to}");
        }
    }

    #[test]
    fn the_happy_path_runs_to_restocked() {
        assert!(transition_allowed("approved", "in_transit"));
        assert!(transition_allowed("in_transit", "received"));
        assert!(transition_allowed("received", "restocked"));
    }

    #[test]
    fn open_returns_can_still_be_cancelled() {
        assert!(transition_allowed("approved", "cancelled"));
        assert!(transition_allowed("in_transit", "cancelled"));
    }

    #[test]
    fn terminal_states_are_final() {
        for from in ["rejected", "cancelled", "restocked"] {
            for to in RETURN_STATUSES {
                assert!(!transition_allowed(from, to), "{from} -> {to}");
            }
        }
    }

    #[test]
    fn steps_cannot_be_skipped_or_repeated() {
        assert!(!transition_allowed("requested", "in_transit"));
        assert!(!transition_allowed("requested", "received"));
        assert!(!transition_allowed("requested", "restocked"));
        assert!(!transition_allowed("in_transit", "approved"));
        assert!(!transition_allowed("received", "received"));
        assert!(!transition_allowed("received", "cancelled"));
        assert!(!transition_allowed("restocked", "restocked"));
    }

    #[test]
    fn only_received_restocks() {
        for from in [
            "requested",
            "approved",
            "in_transit",
            "rejected",
            "cancelled",
        ] {
            assert!(
                !transition_allowed(from, "restocked"),
                "{from} -> restocked"
            );
        }
        assert!(transition_allowed("received", "restocked"));
    }
}
