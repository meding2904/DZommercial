//! Product reviews: the public approved list and the admin moderation queue.
//!
//! Ratings are stored per review and aggregated for the product page by
//! [`aggregate_ratings`], which keeps the rounding rule in one testable place.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::response::Response;
use axum::routing::{get, patch};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::BODY_LIMIT;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::StoreError;
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::helpers;

const PUBLIC_REVIEWS_PATH: &str = "/api/plugins/storeops/products/{product_id}/reviews";
const ADMIN_REVIEWS_PATH: &str = "/api/plugins/storeops/admin/reviews";
const ADMIN_REVIEW_PATH: &str = "/api/plugins/storeops/admin/reviews/{id}";

const REVIEW_COLUMNS: &str = "id, product_id, order_id, user_id, author, rating, title, body,
    status, created_at, updated_at";

const MODERATION_STATUSES: [&str; 2] = ["approved", "rejected"];

const MAX_TITLE: usize = 120;
const MAX_BODY: usize = 2000;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(PUBLIC_REVIEWS_PATH, get(list_public).post(create))
        .route(ADMIN_REVIEWS_PATH, get(queue))
        .route(ADMIN_REVIEW_PATH, patch(moderate))
}

/// One review row as both endpoints render it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Review {
    pub id: String,
    pub product_id: String,
    pub order_id: Option<String>,
    pub user_id: Option<String>,
    pub author: String,
    pub rating: i64,
    pub title: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// The average and count a product page shows.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct RatingSummary {
    pub average: f64,
    pub count: i64,
}

/// Average rating rounded to one decimal; an empty list gives 0 and 0.
#[must_use]
pub fn aggregate_ratings(ratings: &[i64]) -> RatingSummary {
    if ratings.is_empty() {
        return RatingSummary {
            average: 0.0,
            count: 0,
        };
    }
    let count = i64::try_from(ratings.len()).unwrap_or(i64::MAX);
    let sum: i64 = ratings.iter().copied().sum();
    let average = (sum as f64 / count as f64 * 10.0).round() / 10.0;
    RatingSummary { average, count }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewCreatePayload {
    pub rating: i64,
    pub title: String,
    pub body: String,
    pub order_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewModerationPayload {
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct QueueQuery {
    #[serde(default)]
    pub status: Option<String>,
}

fn scan_review(row: &Row) -> Result<Review, StoreError> {
    Ok(Review {
        id: row.get(0)?,
        product_id: row.get(1)?,
        order_id: row.get(2)?,
        user_id: row.get(3)?,
        author: row.get(4)?,
        rating: row.get(5)?,
        title: row.get(6)?,
        body: row.get(7)?,
        status: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

async fn load_review(conn: &Connection, id: &str) -> Result<Option<Review>, StoreError> {
    let mut rows = conn
        .query(
            &format!("SELECT {REVIEW_COLUMNS} FROM storeops_reviews WHERE id = ?"),
            params![id.to_string()],
        )
        .await?;
    match rows.next().await? {
        Some(row) => scan_review(&row).map(Some),
        None => Ok(None),
    }
}

fn review_not_found() -> ApiProblem {
    problem(404, "not_found", "Review not found.")
}

fn fields_problem(fields: HashMap<String, String>) -> ApiProblem {
    problem_fields(422, "validation_error", "Check the marked fields.", fields)
}

/// `GET /api/plugins/storeops/products/{product_id}/reviews`: approved only,
/// newest first, with the aggregate the product page shows.
async fn list_public(
    State(state): State<AppState>,
    Path(product_id): Path<String>,
) -> Result<Response, ApiProblem> {
    helpers::ensure_plugin(&state)?;

    let mut rows = state
        .store
        .conn()
        .query(
            &format!(
                "SELECT {REVIEW_COLUMNS} FROM storeops_reviews
                 WHERE product_id = ? AND status = 'approved'
                 ORDER BY created_at DESC, id DESC"
            ),
            params![product_id],
        )
        .await
        .map_err(|_| internal_error())?;

    let mut reviews = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        reviews.push(scan_review(&row).map_err(|_| internal_error())?);
    }
    let ratings: Vec<i64> = reviews.iter().map(|review| review.rating).collect();
    let summary = aggregate_ratings(&ratings);

    Ok(json_response(
        200,
        &json!({
            "reviews": reviews,
            "average_rating": summary.average,
            "count": summary.count,
        }),
    ))
}

/// `POST /api/plugins/storeops/products/{product_id}/reviews`: a signed-in
/// customer leaves one pending review per product.
async fn create(
    State(state): State<AppState>,
    Path(product_id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    let user = helpers::current_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    match state.store.product_by_id(&product_id, false).await {
        Ok(_) => {}
        Err(StoreError::NotFound) => {
            return Err(problem(404, "not_found", "Product not found."));
        }
        Err(_) => return Err(internal_error()),
    }

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: ReviewCreatePayload = helpers::parse_body(&bytes)?;

    let title = payload.title.trim().to_string();
    let body = payload.body.trim().to_string();
    let order_id = payload
        .order_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let mut fields = HashMap::new();
    if !(1..=5).contains(&payload.rating) {
        fields.insert(
            "rating".to_string(),
            "Choose a rating from 1 to 5.".to_string(),
        );
    }
    if title.chars().count() > MAX_TITLE {
        fields.insert(
            "title".to_string(),
            format!("Use at most {MAX_TITLE} characters."),
        );
    }
    if body.chars().count() > MAX_BODY {
        fields.insert(
            "body".to_string(),
            format!("Use at most {MAX_BODY} characters."),
        );
    }
    if !fields.is_empty() {
        return Err(fields_problem(fields));
    }

    let now = helpers::now_iso();
    let review = Review {
        id: new_id("rev"),
        product_id,
        order_id,
        user_id: Some(user.id.clone()),
        author: user.name,
        rating: payload.rating,
        title,
        body,
        status: "pending".to_string(),
        created_at: now.clone(),
        updated_at: now,
    };

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let existing = {
        let mut rows = tx
            .conn()
            .query(
                "SELECT COUNT(*) FROM storeops_reviews
                 WHERE product_id = ? AND user_id = ? AND status IN ('pending', 'approved')",
                params![review.product_id.clone(), review.user_id.clone()],
            )
            .await
            .map_err(|_| internal_error())?;
        match rows.next().await.map_err(|_| internal_error())? {
            Some(row) => row.get::<i64>(0).map_err(|_| internal_error())?,
            None => 0,
        }
    };
    if existing > 0 {
        let _ = tx.rollback().await;
        return Err(problem(
            409,
            "conflict",
            "You have already reviewed this product.",
        ));
    }

    let written = tx
        .conn()
        .execute(
            "INSERT INTO storeops_reviews
                (id, product_id, order_id, user_id, author, rating, title, body,
                 status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
            params![
                review.id.clone(),
                review.product_id.clone(),
                review.order_id.clone(),
                review.user_id.clone(),
                review.author.clone(),
                review.rating,
                review.title.clone(),
                review.body.clone(),
                review.created_at.clone(),
                review.updated_at.clone(),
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

    Ok(json_response(201, &json!({"review": review})))
}

/// `GET /api/plugins/storeops/admin/reviews?status=pending`.
async fn queue(
    State(state): State<AppState>,
    session_user: SessionUser,
    Query(query): Query<QueueQuery>,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("pending")
        .to_ascii_lowercase();
    if status != "all" && !matches!(status.as_str(), "pending" | "approved" | "rejected") {
        return Err(fields_problem(HashMap::from([(
            "status".to_string(),
            "Choose pending, approved, rejected or all.".to_string(),
        )])));
    }

    let (sql, values) = if status == "all" {
        (
            format!(
                "SELECT {REVIEW_COLUMNS} FROM storeops_reviews
                 ORDER BY created_at DESC, id DESC"
            ),
            Vec::new(),
        )
    } else {
        (
            format!(
                "SELECT {REVIEW_COLUMNS} FROM storeops_reviews
                 WHERE status = ? ORDER BY created_at DESC, id DESC"
            ),
            vec![status],
        )
    };

    let mut rows = state
        .store
        .conn()
        .query(&sql, libsql::params_from_iter(values))
        .await
        .map_err(|_| internal_error())?;
    let mut reviews = Vec::new();
    while let Some(row) = rows.next().await.map_err(|_| internal_error())? {
        reviews.push(scan_review(&row).map_err(|_| internal_error())?);
    }

    Ok(json_response(200, &json!({"reviews": reviews})))
}

/// `PATCH /api/plugins/storeops/admin/reviews/{id}`.
async fn moderate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    session_user: SessionUser,
    request: Request,
) -> Result<Response, ApiProblem> {
    helpers::admin_user(&state, session_user.id()).await?;
    helpers::ensure_plugin(&state)?;

    let bytes = helpers::body_bytes(request, BODY_LIMIT).await?;
    let payload: ReviewModerationPayload = helpers::parse_body(&bytes)?;
    let status = payload.status.trim().to_ascii_lowercase();
    if !MODERATION_STATUSES.contains(&status.as_str()) {
        return Err(fields_problem(HashMap::from([(
            "status".to_string(),
            "Choose approved or rejected.".to_string(),
        )])));
    }

    let tx = state
        .store
        .begin_write()
        .await
        .map_err(|_| internal_error())?;
    let updated_at = helpers::now_iso();
    let affected = tx
        .conn()
        .execute(
            "UPDATE storeops_reviews SET status = ?, updated_at = ? WHERE id = ?",
            params![status.clone(), updated_at, id.clone()],
        )
        .await
        .map_err(|_| internal_error())?;
    if affected == 0 {
        let _ = tx.rollback().await;
        return Err(review_not_found());
    }

    let updated = match load_review(tx.conn(), &id).await {
        Ok(Some(review)) => review,
        Ok(None) => {
            let _ = tx.rollback().await;
            return Err(review_not_found());
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return Err(internal_error());
        }
    };
    tx.commit().await.map_err(|_| internal_error())?;

    Ok(json_response(200, &json!({"review": updated})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_ratings_have_no_average() {
        assert_eq!(
            aggregate_ratings(&[]),
            RatingSummary {
                average: 0.0,
                count: 0
            }
        );
    }

    #[test]
    fn averages_round_to_one_decimal() {
        assert_eq!(
            aggregate_ratings(&[5]),
            RatingSummary {
                average: 5.0,
                count: 1
            }
        );
        assert_eq!(
            aggregate_ratings(&[5, 4]),
            RatingSummary {
                average: 4.5,
                count: 2
            }
        );
        assert_eq!(
            aggregate_ratings(&[5, 4, 4]),
            RatingSummary {
                average: 4.3,
                count: 3
            }
        );
        assert_eq!(
            aggregate_ratings(&[1, 2]),
            RatingSummary {
                average: 1.5,
                count: 2
            }
        );
    }

    #[test]
    fn every_rating_counts() {
        let summary = aggregate_ratings(&[1, 2, 3, 4, 5]);
        assert_eq!(summary.count, 5);
        assert_eq!(summary.average, 3.0);
    }
}
