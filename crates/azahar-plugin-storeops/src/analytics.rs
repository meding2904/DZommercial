//! Storefront analytics: the public event beacon and the admin summary.
//!
//! Events are append-only rows in `storeops_analytics_events`. The summary
//! groups the requested window by event name and traffic source, and always
//! reports the fixed 7, 30 and 90 day windows the dashboard charts.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_httpapi::validate::truncate_runes;
use azahar_ids::new as new_id;
use azahar_store::{StoreError, format_time};
use chrono::{Duration as ChronoDuration, Utc};
use libsql::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::helpers;

const EVENTS_PATH: &str = "/api/plugins/storeops/events";
const SUMMARY_PATH: &str = "/api/plugins/storeops/admin/analytics/summary";

const DEFAULT_DAYS: i64 = 30;
const MAX_DAYS: i64 = 365;
const REPORTED_WINDOWS: [i64; 3] = [7, 30, 90];

const MAX_NAME: usize = 100;
const MAX_SESSION_ID: usize = 200;
const MAX_FIELD: usize = 500;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(EVENTS_PATH, post(record))
        .route(SUMMARY_PATH, get(summary))
}

/// `POST /api/plugins/storeops/events` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventPayload {
    pub name: String,
    pub session_id: String,
    pub path: String,
    pub referrer: String,
    pub utm_source: String,
    pub utm_medium: String,
    pub utm_campaign: String,
    pub value_cents: i64,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize)]
struct GroupTotal {
    key: String,
    events: i64,
    value_cents: i64,
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

/// `POST /api/plugins/storeops/events`: one storefront event, answered with an
/// empty 204 so the beacon never blocks navigation.
async fn record(
    State(state): State<AppState>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: EventPayload = helpers::parse_body(&bytes)?;

    let name = payload.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(fields_problem(HashMap::from([(
            "name".to_string(),
            format!("Enter an event name, up to {MAX_NAME} characters."),
        )])));
    }
    let metadata = if payload.metadata.is_null() {
        json!({})
    } else if payload.metadata.is_object() {
        payload.metadata
    } else {
        return Err(fields_problem(HashMap::from([(
            "metadata".to_string(),
            "Send metadata as a JSON object.".to_string(),
        )])));
    };

    state
        .store
        .conn()
        .execute(
            "INSERT INTO storeops_analytics_events
                (id, name, session_id, user_id, path, referrer, utm_source, utm_medium,
                 utm_campaign, value_cents, metadata, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                new_id("evt"),
                name,
                truncate_runes(payload.session_id.trim(), MAX_SESSION_ID),
                session_user.id().unwrap_or_default().to_string(),
                truncate_runes(payload.path.trim(), MAX_FIELD),
                truncate_runes(payload.referrer.trim(), MAX_FIELD),
                truncate_runes(payload.utm_source.trim(), MAX_FIELD),
                truncate_runes(payload.utm_medium.trim(), MAX_FIELD),
                truncate_runes(payload.utm_campaign.trim(), MAX_FIELD),
                payload.value_cents,
                metadata.to_string(),
                helpers::now_iso(),
            ],
        )
        .await
        .map_err(|_| internal_error())?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

fn parse_days(value: Option<&str>) -> Result<i64, ApiProblem> {
    let Some(raw) = value else {
        return Ok(DEFAULT_DAYS);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(DEFAULT_DAYS);
    }
    match raw.parse::<i64>() {
        Ok(days) if (1..=MAX_DAYS).contains(&days) => Ok(days),
        _ => Err(fields_problem(HashMap::from([(
            "days".to_string(),
            format!("Choose a number of days from 1 to {MAX_DAYS}."),
        )]))),
    }
}

async fn group_totals(
    conn: &Connection,
    column: &str,
    since: &str,
) -> Result<Vec<GroupTotal>, StoreError> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {column}, COUNT(*), COALESCE(SUM(value_cents), 0)
                 FROM storeops_analytics_events
                 WHERE created_at >= ?
                 GROUP BY {column}
                 ORDER BY COUNT(*) DESC, {column} ASC"
            ),
            params![since],
        )
        .await?;
    let mut totals = Vec::new();
    while let Some(row) = rows.next().await? {
        totals.push(GroupTotal {
            key: row.get(0)?,
            events: row.get(1)?,
            value_cents: row.get(2)?,
        });
    }
    Ok(totals)
}

async fn window_totals(conn: &Connection, since: &str) -> Result<(i64, i64), StoreError> {
    let mut rows = conn
        .query(
            "SELECT COUNT(*), COALESCE(SUM(value_cents), 0)
             FROM storeops_analytics_events WHERE created_at >= ?",
            params![since],
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok((0, 0));
    };
    Ok((row.get(0)?, row.get(1)?))
}

fn since_iso(days: i64) -> String {
    format_time(&(Utc::now() - ChronoDuration::days(days)))
}

/// `GET /api/plugins/storeops/admin/analytics/summary?days=30`.
async fn summary(
    State(state): State<AppState>,
    session_user: SessionUser,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let days = parse_days(query.get("days").map(String::as_str))?;
    let since = since_iso(days);
    let conn = state.store.conn();

    let (total_events, total_value_cents) = window_totals(conn, &since)
        .await
        .map_err(|_| internal_error())?;
    let by_name: Vec<Value> = group_totals(conn, "name", &since)
        .await
        .map_err(|_| internal_error())?
        .into_iter()
        .map(|total| {
            json!({
                "name": total.key,
                "events": total.events,
                "value_cents": total.value_cents,
            })
        })
        .collect();
    let by_source: Vec<Value> = group_totals(conn, "utm_source", &since)
        .await
        .map_err(|_| internal_error())?
        .into_iter()
        .map(|total| {
            json!({
                "utm_source": total.key,
                "events": total.events,
                "value_cents": total.value_cents,
            })
        })
        .collect();

    let mut windows = Vec::with_capacity(REPORTED_WINDOWS.len());
    for window in REPORTED_WINDOWS {
        let (events, value_cents) = window_totals(conn, &since_iso(window))
            .await
            .map_err(|_| internal_error())?;
        windows.push(json!({
            "days": window,
            "events": events,
            "value_cents": value_cents,
        }));
    }

    Ok(json_response(
        200,
        &json!({
            "days": days,
            "total_events": total_events,
            "total_value_cents": total_value_cents,
            "by_name": by_name,
            "by_source": by_source,
            "windows": windows,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_defaults_and_bounds() {
        assert_eq!(parse_days(None).expect("default"), 30);
        assert_eq!(parse_days(Some("")).expect("blank"), 30);
        assert_eq!(parse_days(Some(" 7 ")).expect("seven"), 7);
        assert_eq!(parse_days(Some("365")).expect("maximum"), 365);
        for rejected in ["0", "-1", "366", "abc", "2.5"] {
            let problem = parse_days(Some(rejected)).expect_err(rejected);
            assert_eq!(problem.status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(problem.code, "validation_error");
        }
    }

    #[test]
    fn reported_windows_are_fixed() {
        assert_eq!(REPORTED_WINDOWS, [7, 30, 90]);
    }
}
