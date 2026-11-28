//! Background dispatch for notifications, webhooks and order events.

use std::sync::Arc;
use std::time::Duration;

use azahar_httpapi::respond::ApiProblem;
use azahar_store::{Store, StoreError};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::{notifications, webhooks};

const ORDER_CURSOR: &str = "orders_cursor";
const POLL_INTERVAL: Duration = Duration::from_secs(10);

pub async fn run(store: Arc<Store>, shutdown: CancellationToken) {
    let mut ticker = tokio::time::interval(POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = ticker.tick() => {
                if let Err(error) = poll_order_events(&store).await {
                    warn!(error = %error, "storeops order event poll failed");
                }
                match notifications::dispatch_pending(&store).await {
                    Ok((_, failed, _)) if failed > 0 => {
                        warn!(failed, "storeops notification dispatch had failures");
                    }
                    Ok(_) => {}
                    Err(error) => warn!(error = %error, "storeops notification dispatch failed"),
                }
                match webhooks::dispatch_pending(&store).await {
                    Ok((_, failed, _)) if failed > 0 => {
                        warn!(failed, "storeops webhook dispatch had failures");
                    }
                    Ok(_) => {}
                    Err(error) => warn!(error = %error, "storeops webhook dispatch failed"),
                }
            }
        }
    }
}

pub async fn poll_order_events(store: &Store) -> Result<usize, StoreError> {
    let Some(cursor) = read_state(store, ORDER_CURSOR).await? else {
        let mut rows = store
            .conn()
            .query(
                "SELECT COALESCE(MAX(created_at), '1970-01-01T00:00:00Z') FROM orders",
                (),
            )
            .await?;
        let row = rows.next().await?.ok_or(StoreError::NotFound)?;
        let latest: String = row.get(0)?;
        write_state(store, ORDER_CURSOR, &latest).await?;
        return Ok(0);
    };
    let mut rows = store
        .conn()
        .query(
            "SELECT id, number, phone, email, total_cents, status, created_at
             FROM orders WHERE created_at > ?
             ORDER BY created_at ASC, id ASC LIMIT 50",
            libsql::params![cursor],
        )
        .await?;

    let mut processed = 0;
    let mut last_created = None;
    while let Some(row) = rows.next().await? {
        let id: String = row.get(0)?;
        let number: String = row.get(1)?;
        let phone: String = row.get(2)?;
        let email: String = row.get(3)?;
        let total_cents: i64 = row.get(4)?;
        let status: String = row.get(5)?;
        let created_at: String = row.get(6)?;

        let payload = json!({
            "order_id": id,
            "number": number,
            "total": total_cents / 100,
            "total_cents": total_cents,
            "status": status,
        });
        if !phone.trim().is_empty() {
            notifications::enqueue(
                store,
                "whatsapp",
                phone.trim(),
                "order_created",
                "en",
                &payload,
            )
            .await
            .map_err(|error| order_event_error(&id, "enqueue whatsapp notification", error))?;
        }
        if !email.trim().is_empty() {
            notifications::enqueue(
                store,
                "email",
                email.trim(),
                "order_created",
                "en",
                &payload,
            )
            .await
            .map_err(|error| order_event_error(&id, "enqueue email notification", error))?;
        }
        webhooks::emit(store, "order.created", &payload)
            .await
            .map_err(|error| order_event_error(&id, "emit order.created webhook", error))?;
        processed += 1;
        last_created = Some(created_at);
    }

    if let Some(created_at) = last_created {
        write_state(store, ORDER_CURSOR, &created_at).await?;
    }
    Ok(processed)
}

/// A failed enqueue or emit fails the poll before the cursor moves, so the
/// order is picked up again instead of being skipped.
fn order_event_error(order_id: &str, step: &str, error: ApiProblem) -> StoreError {
    warn!(
        order_id,
        step,
        error = %error.message,
        "storeops order event failed"
    );
    StoreError::Database(format!("{step} for order {order_id}: {}", error.message))
}

async fn read_state(store: &Store, key: &str) -> Result<Option<String>, StoreError> {
    let mut rows = store
        .conn()
        .query(
            "SELECT value FROM storeops_worker_state WHERE key = ?",
            libsql::params![key],
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    Ok(Some(row.get(0)?))
}

async fn write_state(store: &Store, key: &str, value: &str) -> Result<(), StoreError> {
    store
        .conn()
        .execute(
            "INSERT INTO storeops_worker_state (key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            libsql::params![key, value],
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_interval_is_short_enough_for_cod() {
        assert!(POLL_INTERVAL <= Duration::from_secs(30));
    }
}
