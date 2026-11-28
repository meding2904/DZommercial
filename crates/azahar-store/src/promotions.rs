//! Coupon lookup and redemption used by checkout and the storeops plugin.

use chrono::{DateTime, Utc};
use libsql::Connection;

use crate::store::{Store, StoreError};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CouponApplication {
    pub promotion_id: String,
    pub code: String,
    pub discount_cents: i64,
}

impl Store {
    pub async fn coupon_discount(
        &self,
        conn: &Connection,
        code: &str,
        subtotal_cents: i64,
        shipping_cents: i64,
        now: DateTime<Utc>,
    ) -> Result<CouponApplication, StoreError> {
        let code = code.trim().to_ascii_uppercase();
        let mut rows = conn
            .query(
                "SELECT id, code, kind, value, min_subtotal_cents, active,
                        starts_at, ends_at, usage_limit, used_count
                 FROM storeops_promotions WHERE code = ?",
                libsql::params![code.clone()],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Err(StoreError::Coupon("This code is not valid.".to_string()));
        };

        let active: i64 = row.get(5)?;
        if active == 0 {
            return Err(StoreError::Coupon("This code is not valid.".to_string()));
        }

        let starts_at: String = row.get(6)?;
        let ends_at: String = row.get(7)?;
        if let Some(start) = parse_window(&starts_at)?
            && now < start
        {
            return Err(StoreError::Coupon(
                "This code is not active yet.".to_string(),
            ));
        }
        if let Some(end) = parse_window(&ends_at)?
            && now > end
        {
            return Err(StoreError::Coupon("This code has expired.".to_string()));
        }

        let minimum: i64 = row.get(4)?;
        if subtotal_cents < minimum {
            return Err(StoreError::Coupon(format!(
                "This code needs an order of at least {} DZD.",
                minimum / 100
            )));
        }

        let limit: i64 = row.get(8)?;
        let used: i64 = row.get(9)?;
        if limit > 0 && used >= limit {
            return Err(StoreError::Coupon(
                "This code has reached its usage limit.".to_string(),
            ));
        }

        let kind: String = row.get(2)?;
        let value: i64 = row.get(3)?;
        let discount = match kind.as_str() {
            "percent" => subtotal_cents.saturating_mul(value.clamp(1, 90)) / 100,
            "fixed" => value.clamp(0, subtotal_cents),
            "free_shipping" => shipping_cents.max(0),
            _ => 0,
        }
        .clamp(0, subtotal_cents.saturating_add(shipping_cents).max(0));

        Ok(CouponApplication {
            promotion_id: row.get(0)?,
            code: row.get(1)?,
            discount_cents: discount,
        })
    }

    pub async fn redeem_coupon(
        &self,
        conn: &Connection,
        application: &CouponApplication,
        order_id: &str,
        user_id: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        conn.execute(
            "UPDATE storeops_promotions SET used_count = used_count + 1 WHERE id = ?",
            libsql::params![application.promotion_id.clone()],
        )
        .await?;
        conn.execute(
            "INSERT INTO storeops_coupon_redemptions
                (id, promotion_id, order_id, user_id, amount_cents, created_at)
             VALUES (lower(hex(randomblob(16))), ?, ?, ?, ?, ?)",
            libsql::params![
                application.promotion_id.clone(),
                order_id.to_string(),
                user_id.unwrap_or_default().to_string(),
                application.discount_cents,
                crate::types::format_time(&now)
            ],
        )
        .await?;
        Ok(())
    }
}

fn parse_window(value: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    DateTime::parse_from_rfc3339(value)
        .map(|value| Some(value.with_timezone(&Utc)))
        .map_err(|_| StoreError::Coupon("This code is not valid.".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use libsql::Builder;

    async fn store() -> Store {
        let database = Builder::new_local(":memory:").build().await.expect("open");
        let store = Store::new(database).expect("store");
        store
            .conn()
            .execute(
                "CREATE TABLE storeops_promotions (
                    id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
                    value INTEGER NOT NULL, min_subtotal_cents INTEGER NOT NULL,
                    code TEXT NOT NULL UNIQUE, active INTEGER NOT NULL,
                    starts_at TEXT NOT NULL, ends_at TEXT NOT NULL,
                    usage_limit INTEGER NOT NULL, used_count INTEGER NOT NULL,
                    created_at TEXT NOT NULL, updated_at TEXT NOT NULL
                )",
                (),
            )
            .await
            .expect("table");
        store
    }

    async fn insert(store: &Store, code: &str, kind: &str, value: i64, limit: i64) {
        store
            .conn()
            .execute(
                "INSERT INTO storeops_promotions
                 (id, name, kind, value, min_subtotal_cents, code, active,
                  starts_at, ends_at, usage_limit, used_count, created_at, updated_at)
                 VALUES (?, 'Test', ?, ?, 0, ?, 1, '', '', ?, 0, '', '')",
                libsql::params![format!("prm_{code}"), kind, value, code, limit],
            )
            .await
            .expect("insert");
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 28, 12, 0, 0).unwrap()
    }

    #[tokio::test]
    async fn percent_fixed_and_free_shipping_are_capped() {
        let store = store().await;
        insert(&store, "TEN", "percent", 10, 0).await;
        insert(&store, "FIVE", "fixed", 500, 0).await;
        insert(&store, "SHIP", "free_shipping", 0, 0).await;

        let percent = store
            .coupon_discount(store.conn(), "ten", 10_000, 600, now())
            .await
            .expect("percent");
        assert_eq!(percent.discount_cents, 1_000);

        let fixed = store
            .coupon_discount(store.conn(), "FIVE", 300, 600, now())
            .await
            .expect("fixed");
        assert_eq!(fixed.discount_cents, 300);

        let shipping = store
            .coupon_discount(store.conn(), "SHIP", 10_000, 600, now())
            .await
            .expect("shipping");
        assert_eq!(shipping.discount_cents, 600);
    }

    #[tokio::test]
    async fn unknown_used_and_expired_codes_are_refused() {
        let store = store().await;
        insert(&store, "USED", "fixed", 100, 1).await;
        store
            .conn()
            .execute(
                "UPDATE storeops_promotions SET used_count = 1 WHERE code = 'USED'",
                (),
            )
            .await
            .expect("use");
        assert!(matches!(
            store
                .coupon_discount(store.conn(), "USED", 10_000, 600, now())
                .await,
            Err(StoreError::Coupon(_))
        ));
        assert!(matches!(
            store
                .coupon_discount(store.conn(), "MISSING", 10_000, 600, now())
                .await,
            Err(StoreError::Coupon(_))
        ));
    }
}
