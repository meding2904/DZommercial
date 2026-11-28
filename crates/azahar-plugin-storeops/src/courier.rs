//! Courier rates, labels, manifests and the public tracking page.
//!
//! The rate endpoint compares the built-in dzship table with an optional
//! configured partner adapter and returns the quotes cheapest first. Labels are
//! rendered locally as plain text; no courier API is called.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::routing::{get, post};
use azahar_httpapi::AppState;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{Order, StoreError, decode_courier_events, format_time};
use chrono::Utc;
use libsql::{Connection, Row, params};
use serde::Serialize;
use serde_json::json;

use crate::helpers::{ensure_plugin, staff_user};

/// The courier whose flat table this adapter quotes.
pub const RATE_PROVIDER: &str = "dzship";

const HOME_CENTS: i64 = 600;
const STOPDESK_CENTS: i64 = 400;
const DEEP_SOUTH_CENTS: i64 = 900;

/// Wilayas the store treats as deep south for delivery pricing.
pub const DEEP_SOUTH_WILAYAS: [i32; 6] = [11, 30, 33, 37, 47, 58];

const MANIFEST_COLUMNS: &str = "id, provider, label_count, status, created_at, closed_at";
const LABEL_COLUMNS: &str = "id, order_id, provider, tracking_number, label_data, created_at";

/// One rate quote from any adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateQuote {
    pub provider: String,
    pub wilaya: i32,
    pub delivery_type: &'static str,
    pub amount_cents: i64,
    pub eta_days: i64,
}

/// The one carrier adapter this module has. It answers a local flat table and
/// makes no network call, which is the whole point of the foundation: a real
/// rate shop can drop in beside it behind the same route.
#[must_use]
pub fn quote_rate(wilaya: i32, delivery_type: &str) -> Option<RateQuote> {
    if !(1..=58).contains(&wilaya) {
        return None;
    }
    let delivery_type = match delivery_type.trim().to_ascii_lowercase().as_str() {
        "" | "home" => "home",
        "stopdesk" => "stopdesk",
        _ => return None,
    };
    let deep_south = DEEP_SOUTH_WILAYAS.contains(&wilaya);
    let amount_cents = if deep_south {
        DEEP_SOUTH_CENTS
    } else if delivery_type == "stopdesk" {
        STOPDESK_CENTS
    } else {
        HOME_CENTS
    };
    let eta_days = if deep_south {
        5
    } else if delivery_type == "stopdesk" {
        2
    } else {
        3
    };
    Some(RateQuote {
        provider: RATE_PROVIDER.to_string(),
        wilaya,
        delivery_type,
        amount_cents,
        eta_days,
    })
}

/// A second adapter configured by the deployment. `AZAHAR_COURIER_RATE_URL`
/// must answer `{"amount_cents": 650, "eta_days": 3}` for the query string
/// `?wilaya=16&delivery_type=home`. Unset or unreachable means the comparison
/// simply returns the dzship quote.
async fn partner_quote(
    client: &reqwest::Client,
    wilaya: i32,
    delivery_type: &'static str,
) -> Option<RateQuote> {
    let url = std::env::var("AZAHAR_COURIER_RATE_URL").ok()?;
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    #[derive(serde::Deserialize)]
    struct PartnerRate {
        amount_cents: i64,
        eta_days: i64,
        #[serde(default)]
        provider: String,
    }
    let response = client
        .get(url)
        .query(&[
            ("wilaya", wilaya.to_string()),
            ("delivery_type", delivery_type.to_string()),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let rate: PartnerRate = response.json().await.ok()?;
    Some(RateQuote {
        provider: if rate.provider.trim().is_empty() {
            "partner".to_string()
        } else {
            rate.provider.trim().to_string()
        },
        wilaya,
        delivery_type,
        amount_cents: rate.amount_cents.max(0),
        eta_days: rate.eta_days.max(0),
    })
}

/// Cheapest first, then fastest, then stable provider name.
#[must_use]
pub fn compare_quotes(mut quotes: Vec<RateQuote>) -> Vec<RateQuote> {
    quotes.sort_by(|left, right| {
        left.amount_cents
            .cmp(&right.amount_cents)
            .then_with(|| left.eta_days.cmp(&right.eta_days))
            .then_with(|| left.provider.cmp(&right.provider))
    });
    quotes
}

/// Renders the printable plain-text label for an order.
#[must_use]
pub fn render_label(order: &Order) -> String {
    let mut lines = vec![
        "AZAHAR STORE - COURIER LABEL".to_string(),
        "--------------------------------".to_string(),
        format!("Order: {}", order.number),
        format!("Recipient: {}", order.name),
        format!("Phone: {}", order.phone),
        format!("Address: {}", order.address),
        format!("Wilaya: {} {}", order.wilaya_code, order.wilaya_name),
        format!("Commune: {}", order.commune_name),
        format!("COD: {}", format_dzd(order.total_cents)),
        format!("Tracking: {}", order.tracking_number),
    ];
    if !order.stop_desk_name.trim().is_empty() {
        let tracking = lines.pop().unwrap_or_default();
        lines.push(format!("Stop desk: {}", order.stop_desk_name));
        lines.push(tracking);
    }
    lines.join("\n")
}

/// DZD money for the label, with the fils only when there are any.
fn format_dzd(cents: i64) -> String {
    let amount = cents.unsigned_abs();
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}{}.{:02} DZD", amount / 100, amount % 100)
}

async fn require_staff(state: &AppState, session_user: Option<&str>) -> Result<(), ApiProblem> {
    staff_user(state, session_user).await?;
    ensure_plugin(state)?;
    Ok(())
}

fn parse_wilaya(raw: Option<&str>) -> Result<i32, ApiProblem> {
    match raw.unwrap_or_default().trim().parse::<i32>() {
        Ok(code) if (1..=58).contains(&code) => Ok(code),
        _ => Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "wilaya".to_string(),
                "Choose a wilaya between 1 and 58.".to_string(),
            )]),
        )),
    }
}

fn parse_delivery_type(raw: Option<&str>) -> Result<&'static str, ApiProblem> {
    match raw.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "" | "home" => Ok("home"),
        "stopdesk" => Ok("stopdesk"),
        _ => Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "delivery_type".to_string(),
                "Choose home or stopdesk.".to_string(),
            )]),
        )),
    }
}

/// `GET /api/plugins/storeops/admin/courier/rates?wilaya=16&delivery_type=home`.
pub async fn rates(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let wilaya = parse_wilaya(query.get("wilaya").map(String::as_str))?;
    let delivery_type = parse_delivery_type(query.get("delivery_type").map(String::as_str))?;
    let primary = quote_rate(wilaya, delivery_type).ok_or_else(internal_error)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|_| internal_error())?;
    let mut quotes = vec![primary];
    if let Some(partner) = partner_quote(&client, wilaya, delivery_type).await {
        quotes.push(partner);
    }
    let quotes = compare_quotes(quotes);
    let cheapest = quotes.first().ok_or_else(internal_error)?;

    Ok(json_response(
        200,
        &json!({
            "provider": cheapest.provider,
            "wilaya": cheapest.wilaya,
            "delivery_type": cheapest.delivery_type,
            "amount_cents": cheapest.amount_cents,
            "eta_days": cheapest.eta_days,
            "quotes": quotes.iter().map(|quote| json!({
                "provider": quote.provider,
                "amount_cents": quote.amount_cents,
                "eta_days": quote.eta_days,
            })).collect::<Vec<_>>(),
        }),
    ))
}

/// `POST /api/plugins/storeops/admin/orders/{id}/label`.
pub async fn create_label(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let order = state
        .store
        .order_by_id(&id)
        .await
        .map_err(|error| match error {
            StoreError::NotFound => problem(404, "not_found", "Order not found."),
            _ => internal_error(),
        })?;
    if order.tracking_number.trim().is_empty() {
        return Err(problem(
            409,
            "conflict",
            "This order has no tracking number yet.",
        ));
    }

    let provider = {
        let key = order.courier_key.trim();
        if key.is_empty() {
            "sandbox".to_string()
        } else {
            key.to_string()
        }
    };
    let label_data = render_label(&order);
    let label_id = new_id("lbl");
    let now = Utc::now();
    let created_at = format_time(&now);

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    if tx
        .conn()
        .execute(
            "INSERT INTO storeops_courier_labels
             (id, order_id, provider, tracking_number, label_data, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![
                label_id.clone(),
                order.id.clone(),
                provider,
                order.tracking_number.clone(),
                label_data.clone(),
                created_at,
            ],
        )
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return Err(internal_error());
    }
    if tx.commit().await.is_err() {
        return Err(internal_error());
    }

    Ok(json_response(
        201,
        &json!({"id": label_id, "label": label_data}),
    ))
}

#[derive(Debug, Clone, Serialize)]
struct LabelRow {
    id: String,
    order_id: String,
    provider: String,
    tracking_number: String,
    label_data: String,
    created_at: String,
}

fn scan_label(row: &Row) -> Result<LabelRow, libsql::Error> {
    Ok(LabelRow {
        id: row.get(0)?,
        order_id: row.get(1)?,
        provider: row.get(2)?,
        tracking_number: row.get(3)?,
        label_data: row.get(4)?,
        created_at: row.get(5)?,
    })
}

/// `GET /api/plugins/storeops/admin/courier/labels?order_id=`.
pub async fn list_labels(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let order_id = query
        .get("order_id")
        .map(|value| value.trim())
        .unwrap_or_default();
    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {LABEL_COLUMNS} FROM storeops_courier_labels
                 WHERE (? = '' OR order_id = ?)
                 ORDER BY created_at DESC, rowid DESC"
            ),
            params![order_id, order_id],
        )
        .await
        .map_err(|_| internal_error())?;

    let mut labels = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        labels.push(scan_label(&row).map_err(|_| internal_error())?);
    }
    Ok(json_response(200, &json!({"labels": labels})))
}

#[derive(Debug, Clone, Serialize)]
struct ManifestRow {
    id: String,
    provider: String,
    label_count: i64,
    status: String,
    created_at: String,
    closed_at: String,
}

fn scan_manifest(row: &Row) -> Result<ManifestRow, libsql::Error> {
    Ok(ManifestRow {
        id: row.get(0)?,
        provider: row.get(1)?,
        label_count: row.get(2)?,
        status: row.get(3)?,
        created_at: row.get(4)?,
        closed_at: row.get(5)?,
    })
}

async fn manifest_by_id(conn: &Connection, id: &str) -> Result<ManifestRow, StoreError> {
    let mut rows = conn
        .query(
            &format!("SELECT {MANIFEST_COLUMNS} FROM storeops_courier_manifests WHERE id = ?"),
            params![id],
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Err(StoreError::NotFound);
    };
    Ok(scan_manifest(&row)?)
}

/// `GET /api/plugins/storeops/admin/courier/manifests`.
pub async fn list_manifests(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {MANIFEST_COLUMNS} FROM storeops_courier_manifests
                 ORDER BY created_at DESC, rowid DESC"
            ),
            (),
        )
        .await
        .map_err(|_| internal_error())?;

    let mut manifests = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        manifests.push(scan_manifest(&row).map_err(|_| internal_error())?);
    }
    Ok(json_response(200, &json!({"manifests": manifests})))
}

/// `POST /api/plugins/storeops/admin/courier/manifests`.
///
/// The schema has no label/manifest join table, so a manifest claims the
/// oldest unclaimed labels: the sum of every manifest's `label_count` is the
/// offset into the label list. This is deterministic, stable across restarts,
/// and needs no extra table.
pub async fn create_manifest(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let now = Utc::now();
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    match create_manifest_in(tx.conn(), now).await {
        Ok((manifest, count)) => {
            if tx.commit().await.is_err() {
                return Err(internal_error());
            }
            Ok(json_response(
                201,
                &json!({"id": manifest.id, "count": count}),
            ))
        }
        Err(problem) => {
            let _ = tx.rollback().await;
            Err(problem)
        }
    }
}

async fn create_manifest_in(
    conn: &Connection,
    now: chrono::DateTime<Utc>,
) -> Result<(ManifestRow, i64), ApiProblem> {
    let manifested = scalar_i64(
        conn,
        "SELECT COALESCE(SUM(label_count), 0) FROM storeops_courier_manifests",
    )
    .await?;
    let total = scalar_i64(conn, "SELECT COUNT(*) FROM storeops_courier_labels").await?;
    let count = (total - manifested).max(0);

    let provider = if count > 0 {
        let mut rows = conn
            .query(
                "SELECT provider FROM storeops_courier_labels
                 ORDER BY created_at ASC, rowid ASC LIMIT 1 OFFSET ?",
                params![manifested],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => row.get(0).map_err(|_| internal_error())?,
            None => "sandbox".to_string(),
        }
    } else {
        "sandbox".to_string()
    };

    let manifest = ManifestRow {
        id: new_id("mnf"),
        provider,
        label_count: count,
        status: "open".to_string(),
        created_at: format_time(&now),
        closed_at: String::new(),
    };
    conn.execute(
        "INSERT INTO storeops_courier_manifests
         (id, provider, label_count, status, created_at, closed_at)
         VALUES (?, ?, ?, ?, ?, ?)",
        params![
            manifest.id.clone(),
            manifest.provider.clone(),
            manifest.label_count,
            manifest.status.clone(),
            manifest.created_at.clone(),
            manifest.closed_at.clone(),
        ],
    )
    .await
    .map_err(|_| internal_error())?;

    Ok((manifest, count))
}

async fn scalar_i64(conn: &Connection, query: &str) -> Result<i64, ApiProblem> {
    let mut rows = conn.query(query, ()).await.map_err(|_| internal_error())?;
    let row = rows
        .next()
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(internal_error)?;
    row.get(0).map_err(|_| internal_error())
}

/// `POST /api/plugins/storeops/admin/courier/manifests/{id}/close`.
pub async fn close_manifest(
    State(state): State<AppState>,
    SessionUser(session_user): SessionUser,
    Path(id): Path<String>,
) -> Result<Response, ApiProblem> {
    require_staff(&state, session_user.as_deref()).await?;

    let now = Utc::now();
    let closed_at = format_time(&now);
    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    match close_manifest_in(tx.conn(), &id, &closed_at).await {
        Ok(manifest) => {
            if tx.commit().await.is_err() {
                return Err(internal_error());
            }
            Ok(json_response(200, &json!({"manifest": manifest})))
        }
        Err(problem) => {
            let _ = tx.rollback().await;
            Err(problem)
        }
    }
}

async fn close_manifest_in(
    conn: &Connection,
    id: &str,
    closed_at: &str,
) -> Result<ManifestRow, ApiProblem> {
    let affected = conn
        .execute(
            "UPDATE storeops_courier_manifests
             SET status = 'closed', closed_at = ?
             WHERE id = ? AND status = 'open'",
            params![closed_at, id],
        )
        .await
        .map_err(|_| internal_error())?;
    if affected == 0 {
        return match manifest_by_id(conn, id).await {
            Ok(_) => Err(problem(
                409,
                "invalid_transition",
                "This manifest is already closed.",
            )),
            Err(StoreError::NotFound) => Err(problem(404, "not_found", "Manifest not found.")),
            Err(_) => Err(internal_error()),
        };
    }
    manifest_by_id(conn, id).await.map_err(|error| match error {
        StoreError::NotFound => problem(404, "not_found", "Manifest not found."),
        _ => internal_error(),
    })
}

/// `GET /api/plugins/storeops/tracking/{number}`.
///
/// Public by design and free of customer PII: only the order number and the
/// courier status history are returned.
pub async fn tracking(
    State(state): State<AppState>,
    Path(number): Path<String>,
) -> Result<Response, ApiProblem> {
    ensure_plugin(&state)?;

    let number = number.trim();
    if number.is_empty() {
        return Err(problem(404, "not_found", "Tracking number not found."));
    }
    let mut rows = state
        .store
        .conn()
        .query(
            "SELECT number, status, courier_status, courier_events, tracking_number
             FROM orders WHERE tracking_number = ? LIMIT 1",
            params![number],
        )
        .await
        .map_err(|_| internal_error())?;
    let Some(row) = rows.next().await.map_err(|_| internal_error())? else {
        return Err(problem(404, "not_found", "Tracking number not found."));
    };

    let order_number: String = row.get(0).map_err(|_| internal_error())?;
    let status: String = row.get(1).map_err(|_| internal_error())?;
    let courier_status: String = row.get(2).map_err(|_| internal_error())?;
    let events: String = row.get(3).map_err(|_| internal_error())?;
    let tracking_number: String = row.get(4).map_err(|_| internal_error())?;

    Ok(json_response(
        200,
        &json!({
            "order_number": order_number,
            "status": status,
            "courier_status": courier_status,
            "courier_events": decode_courier_events(&events),
            "tracking_number": tracking_number,
        }),
    ))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/storeops/admin/courier/rates", get(rates))
        .route(
            "/api/plugins/storeops/admin/orders/{id}/label",
            post(create_label),
        )
        .route(
            "/api/plugins/storeops/admin/courier/labels",
            get(list_labels),
        )
        .route(
            "/api/plugins/storeops/admin/courier/manifests",
            get(list_manifests).post(create_manifest),
        )
        .route(
            "/api/plugins/storeops/admin/courier/manifests/{id}/close",
            post(close_manifest),
        )
        .route("/api/plugins/storeops/tracking/{number}", get(tracking))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Order {
        Order {
            number: "AZ-2026-0007".to_string(),
            name: "Amina Belkacem".to_string(),
            phone: "0550123456".to_string(),
            address: "12 Rue Didouche Mourad".to_string(),
            wilaya_code: 16,
            wilaya_name: "Alger".to_string(),
            commune_name: "Alger Centre".to_string(),
            total_cents: 125_050,
            tracking_number: "DZ123456789".to_string(),
            ..Order::default()
        }
    }

    #[test]
    fn flat_rate_table_matches_the_storefront_prices() {
        assert_eq!(
            quote_rate(16, "home").map(|quote| quote.amount_cents),
            Some(600)
        );
        assert_eq!(
            quote_rate(16, "stopdesk").map(|quote| quote.amount_cents),
            Some(400)
        );
        assert_eq!(
            quote_rate(16, " HOME ").map(|quote| quote.amount_cents),
            Some(600)
        );
    }

    #[test]
    fn deep_south_beats_the_delivery_type() {
        for wilaya in DEEP_SOUTH_WILAYAS {
            assert_eq!(
                quote_rate(wilaya, "home").map(|quote| quote.amount_cents),
                Some(900),
                "wilaya {wilaya}"
            );
            assert_eq!(
                quote_rate(wilaya, "stopdesk").map(|quote| quote.amount_cents),
                Some(900),
                "wilaya {wilaya}"
            );
        }
    }

    #[test]
    fn quote_rejects_unknown_wilayas_and_types() {
        assert!(quote_rate(0, "home").is_none());
        assert!(quote_rate(59, "home").is_none());
        assert!(quote_rate(16, "drone").is_none());
        assert!(quote_rate(16, "  ").is_some());
    }

    #[test]
    fn eta_days_follow_the_zone() {
        assert_eq!(quote_rate(16, "home").map(|quote| quote.eta_days), Some(3));
        assert_eq!(
            quote_rate(16, "stopdesk").map(|quote| quote.eta_days),
            Some(2)
        );
        assert_eq!(quote_rate(11, "home").map(|quote| quote.eta_days), Some(5));
    }

    #[test]
    fn label_renders_every_required_field() {
        let label = render_label(&order());
        for expected in [
            "AZ-2026-0007",
            "Amina Belkacem",
            "0550123456",
            "12 Rue Didouche Mourad",
            "Wilaya: 16 Alger",
            "Commune: Alger Centre",
            "COD: 1250.50 DZD",
            "Tracking: DZ123456789",
        ] {
            assert!(
                label.contains(expected),
                "missing {expected:?} in {label:?}"
            );
        }
    }

    #[test]
    fn label_includes_a_stop_desk_only_when_one_is_set() {
        let mut order = order();
        order.delivery_type = "stopdesk".to_string();
        order.stop_desk_name = "Agence Alger Centre".to_string();
        let label = render_label(&order);
        assert!(label.contains("Stop desk: Agence Alger Centre"));
        assert!(label.ends_with("Tracking: DZ123456789"));
    }

    #[test]
    fn dzd_formatting_keeps_fils_and_negative_signs() {
        assert_eq!(format_dzd(0), "0.00 DZD");
        assert_eq!(format_dzd(60_000), "600.00 DZD");
        assert_eq!(format_dzd(125_050), "1250.50 DZD");
        assert_eq!(format_dzd(-1_205), "-12.05 DZD");
    }
}

#[cfg(test)]
mod rate_comparison_tests {
    use super::*;

    fn quote(provider: &str, amount_cents: i64, eta_days: i64) -> RateQuote {
        RateQuote {
            provider: provider.to_string(),
            wilaya: 16,
            delivery_type: "home",
            amount_cents,
            eta_days,
        }
    }

    #[test]
    fn comparison_orders_by_price_then_speed_then_name() {
        let quotes = compare_quotes(vec![
            quote("slow-cheap", 500, 5),
            quote("fast", 700, 1),
            quote("fast-cheap", 500, 2),
        ]);
        assert_eq!(
            quotes
                .iter()
                .map(|quote| quote.provider.as_str())
                .collect::<Vec<_>>(),
            ["fast-cheap", "slow-cheap", "fast"]
        );
    }

    #[test]
    fn one_adapter_is_still_a_valid_comparison() {
        let quotes = compare_quotes(vec![quote("dzship", 600, 3)]);
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].provider, "dzship");
    }
}
