use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use azahar_config::Config;
use azahar_courier::{
    Commune, Courier, Desk, Error as CourierError, OrderRequest, Shipment, Tracking, Wilaya,
};
use azahar_db::PluginMigration;
use azahar_httpapi::session_layer::session_layer;
use azahar_httpapi::session_store::LibsqlSessionStore;
use azahar_httpapi::{AppState, build_router};
use azahar_plugins::Registry;
use azahar_store::{Store, format_time};
use chrono::Utc;
use libsql::Builder;
use tower::ServiceExt;

use azahar_plugin_storeops::storeops_routes;

struct NoopCourier;

#[async_trait::async_trait]
impl Courier for NoopCourier {
    async fn wilayas(&self) -> Result<Vec<Wilaya>, CourierError> {
        Ok(Vec::new())
    }
    async fn wilaya(&self, _code: i32) -> Result<Wilaya, CourierError> {
        Err(CourierError::UnknownWilaya)
    }
    async fn communes(&self, _wilaya_code: i32) -> Result<Vec<Commune>, CourierError> {
        Ok(Vec::new())
    }
    async fn commune(&self, _wilaya_code: i32, _name: &str) -> Result<String, CourierError> {
        Err(CourierError::UnknownCommune)
    }
    async fn desks(&self, _wilaya_code: i32) -> Result<Vec<Desk>, CourierError> {
        Ok(Vec::new())
    }
    async fn desk(&self, _wilaya_code: i32, _id: &str) -> Result<Desk, CourierError> {
        Err(CourierError::UnknownDesk)
    }
    async fn create_order(&self, _request: OrderRequest) -> Result<Shipment, CourierError> {
        Err(CourierError::NoSnapshot)
    }
    async fn track(
        &self,
        _courier_key: &str,
        _tracking_number: &str,
    ) -> Result<Tracking, CourierError> {
        Err(CourierError::NoSnapshot)
    }
}

async fn app() -> (Router, Arc<Store>) {
    let database = Builder::new_local(":memory:").build().await.expect("open");
    let store = Arc::new(Store::new(database).expect("store"));
    azahar_db::migrate(store.conn()).await.expect("migrate");
    let migrations: Vec<PluginMigration> = azahar_plugin_storeops::migrations()
        .into_iter()
        .map(|migration| PluginMigration {
            plugin_id: "storeops".to_string(),
            version: migration.version,
            sql: migration.sql,
        })
        .collect();
    azahar_db::migrate_plugins(store.conn(), migrations)
        .await
        .expect("plugin migrations");

    let mut registry = Registry::new();
    registry
        .register(Arc::new(azahar_plugin_storeops::new()))
        .expect("register");
    let cfg = Config {
        app_env: "development".to_string(),
        plugin_secret_key: "test-plugin-secret-key-2026".to_string(),
        ..Config::default()
    };
    let state = AppState::new(cfg.clone(), store.clone(), registry, Arc::new(NoopCourier));
    let sessions = session_layer(
        LibsqlSessionStore::new(store.conn().clone()),
        false,
        chrono::Duration::hours(1),
    );
    (build_router(state, sessions, storeops_routes()), store)
}

fn request(method: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request")
}

fn csrf(mut request: Request<Body>) -> Request<Body> {
    request
        .headers_mut()
        .insert("x-requested-with", "azahar-web".parse().unwrap());
    request
        .headers_mut()
        .insert("x-csrf-token", "test-token".parse().unwrap());
    request
        .headers_mut()
        .insert(header::COOKIE, "azahar_csrf=test-token".parse().unwrap());
    request
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("body")
        .to_vec();
    (status, body)
}

#[tokio::test]
async fn public_storeops_routes_answer() {
    let (app, store) = app().await;
    store
        .conn()
        .execute(
            "INSERT INTO storeops_promotions
             (id, name, kind, value, min_subtotal_cents, code, active,
              starts_at, ends_at, usage_limit, used_count, created_at, updated_at)
             VALUES ('prm_test', 'Test', 'percent', 10, 0, 'TEN', 1, '', '', 0, 0, '', '')",
            (),
        )
        .await
        .expect("promotion");

    store
        .conn()
        .query("SELECT term, expansion FROM storeops_search_synonyms", ())
        .await
        .expect("synonyms table");
    let (status, body) = send(&app, request("GET", "/api/plugins/storeops/search?q=oil")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    let (status, _) = send(
        &app,
        request("GET", "/api/plugins/storeops/products/prd_x/reviews"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let mut coupon = csrf(request("POST", "/api/plugins/storeops/coupons/validate"));
    coupon
        .headers_mut()
        .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    *coupon.body_mut() = Body::from(r#"{"code":"TEN","subtotal_cents":10000}"#);
    let (status, body) = send(&app, coupon).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("\"discount_cents\":1000"));

    let (status, _) = send(
        &app,
        request("GET", "/api/plugins/storeops/tracking/UNKNOWN"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn admin_and_api_key_routes_reject_anonymous_requests() {
    let (app, _) = app().await;
    let (status, _) = send(
        &app,
        request("GET", "/api/plugins/storeops/admin/cod/queue"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, request("GET", "/api/plugins/storeops/api/whoami")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn coupon_redemption_moves_the_usage_counter() {
    let (_app, store) = app().await;
    let coupon = store
        .coupon_discount(store.conn(), "none", 10_000, 600, Utc::now())
        .await;
    assert!(coupon.is_err());

    store
        .conn()
        .execute(
            "INSERT INTO storeops_promotions
             (id, name, kind, value, min_subtotal_cents, code, active,
              starts_at, ends_at, usage_limit, used_count, created_at, updated_at)
             VALUES ('prm_test', 'Test', 'fixed', 500, 0, 'FIVE', 1, '', '', 0, 0, '', '')",
            (),
        )
        .await
        .expect("promotion");
    let applied = store
        .coupon_discount(store.conn(), "five", 10_000, 600, Utc::now())
        .await
        .expect("coupon");
    assert_eq!(applied.discount_cents, 500);
    let now = format_time(&Utc::now());
    store
        .redeem_coupon(store.conn(), &applied, "ord_test", None, Utc::now())
        .await
        .expect("redeem");
    let mut rows = store
        .conn()
        .query(
            "SELECT used_count FROM storeops_promotions WHERE id = 'prm_test'",
            (),
        )
        .await
        .expect("query");
    let row = rows.next().await.expect("row").expect("present");
    let used: i64 = row.get(0).expect("used");
    assert_eq!(used, 1);
    assert!(!now.is_empty());
}
