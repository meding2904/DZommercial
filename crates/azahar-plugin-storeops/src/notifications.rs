//! Notification templates, the delivery outbox and provider dispatch.
//!
//! The outbox stores the recipient, the template reference and the template
//! values. Rendering happens at dispatch time so a template edit applies to
//! every queued message that has not been sent yet.

use std::collections::HashMap;
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::response::Response;
use axum::routing::{get, post};
use azahar_httpapi::AppState;
use azahar_httpapi::extract::JsonBody;
use azahar_httpapi::middleware::internal_error;
use azahar_httpapi::respond::{ApiProblem, json_response, problem, problem_fields};
use azahar_httpapi::session_layer::SessionUser;
use azahar_ids::new as new_id;
use azahar_store::{Store, StoreError};
use chrono::Utc;
use libsql::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::helpers::{admin_user, ensure_plugin, now_iso};

pub const OUTBOX_PATH: &str = "/api/plugins/storeops/admin/notifications/outbox";
pub const SEND_PATH: &str = "/api/plugins/storeops/admin/notifications/send";
pub const DISPATCH_PATH: &str = "/api/plugins/storeops/admin/notifications/dispatch";
pub const TEMPLATES_PATH: &str = "/api/plugins/storeops/admin/notifications/templates";

/// Delivery channels the plugin supports. WhatsApp is the primary channel for
/// Algerian storefronts; email and SMS share the same outbox.
pub const CHANNELS: [&str; 3] = ["email", "sms", "whatsapp"];

const DISPATCH_LIMIT: i64 = 20;
const OUTBOX_LIMIT: i64 = 100;
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ERROR_CHARS: usize = 500;
const REDACTED: &str = "[redacted]";

/// Payload keys that must never reach the outbox listing: a reset token or a
/// magic link would let an admin impersonate the recipient.
const SENSITIVE_PAYLOAD_KEYS: [&str; 2] = ["token", "link"];

/// The worker and the admin dispatch route both drain the same outbox. One
/// process-wide guard keeps them from picking up the same batch twice.
static DISPATCH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(OUTBOX_PATH, get(list_outbox))
        .route(SEND_PATH, post(send))
        .route(DISPATCH_PATH, post(dispatch))
        .route(TEMPLATES_PATH, get(list_templates).post(create_template))
}

/// One message template. `channel`, `event` and `locale` are unique together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub id: String,
    pub channel: String,
    pub event: String,
    pub locale: String,
    pub subject: String,
    pub body: String,
    pub provider_template: String,
    pub active: bool,
}

/// One queued message, with the template values that render it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OutboxRow {
    pub id: String,
    pub channel: String,
    pub recipient: String,
    pub template_id: String,
    pub payload: Value,
    pub status: String,
    pub attempts: i64,
    pub last_error: String,
    pub scheduled_at: String,
    pub sent_at: String,
    pub created_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SendRequest {
    channel: String,
    recipient: String,
    event: String,
    locale: String,
    payload: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateTemplateRequest {
    channel: String,
    event: String,
    locale: String,
    subject: String,
    body: String,
    provider_template: String,
    active: Option<bool>,
}

/// A validated outbox entry, before the template is resolved.
#[derive(Debug)]
struct ValidMessage {
    channel: &'static str,
    recipient: String,
    event: String,
    locale: String,
}

/// One pending row joined with its template body.
struct PendingMessage {
    id: String,
    channel: String,
    recipient: String,
    payload: Value,
    attempts: i64,
    locale: String,
    subject: String,
    body: String,
    provider_template: String,
}

struct Providers {
    whatsapp_phone_id: String,
    whatsapp_token: String,
    whatsapp_template: String,
    email_api_key: String,
    email_from: String,
    sms_url: String,
    sms_token: String,
}

impl Providers {
    fn from_env() -> Self {
        Self {
            whatsapp_phone_id: env_value("AZAHAR_WHATSAPP_PHONE_ID"),
            whatsapp_token: env_value("AZAHAR_WHATSAPP_TOKEN"),
            whatsapp_template: env_value("AZAHAR_WHATSAPP_TEMPLATE"),
            email_api_key: env_value("AZAHAR_EMAIL_API_KEY"),
            email_from: env_value("AZAHAR_EMAIL_FROM"),
            sms_url: env_value("AZAHAR_SMS_URL"),
            sms_token: env_value("AZAHAR_SMS_TOKEN"),
        }
    }
}

fn env_value(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_string()
}

/// Returns the canonical channel name, or `None` for anything unsupported.
#[must_use]
pub fn normalize_channel(raw: &str) -> Option<&'static str> {
    let channel = raw.trim().to_ascii_lowercase();
    CHANNELS.iter().copied().find(|known| *known == channel)
}

fn normalize_locale(raw: &str) -> String {
    let locale = raw.trim().to_ascii_lowercase();
    if locale.is_empty() {
        "en".to_string()
    } else {
        locale
    }
}

/// Replaces `{{key}}` with the matching payload value. A missing or null value
/// renders as an empty string so a template bug never leaks `{{key}}` to a
/// customer.
#[must_use]
pub fn render(template: &str, payload: &Value) -> String {
    let Some(values) = payload.as_object() else {
        return template.to_string();
    };
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        rendered.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            rendered.push_str(&rest[start..]);
            return rendered;
        };
        if let Some(value) = values.get(after_open[..end].trim()) {
            match value {
                Value::Null => {}
                Value::String(text) => rendered.push_str(text),
                other => rendered.push_str(&other.to_string()),
            }
        }
        rest = &after_open[end + 2..];
    }
    rendered.push_str(rest);
    rendered
}

fn validate_message(
    channel: &str,
    recipient: &str,
    event: &str,
    locale: &str,
) -> Result<ValidMessage, ApiProblem> {
    let mut fields = HashMap::new();
    let normalized = normalize_channel(channel);
    if normalized.is_none() {
        fields.insert(
            "channel".to_string(),
            "Choose email, sms or whatsapp.".to_string(),
        );
    }
    let recipient = recipient.trim().to_string();
    if recipient.is_empty() {
        fields.insert("recipient".to_string(), "Enter a recipient.".to_string());
    } else if normalized == Some("email") && !recipient.contains('@') {
        fields.insert(
            "recipient".to_string(),
            "Enter a valid email address.".to_string(),
        );
    }
    let event = event.trim().to_string();
    if event.is_empty() {
        fields.insert("event".to_string(), "Choose an event.".to_string());
    }
    if !fields.is_empty() {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            fields,
        ));
    }
    Ok(ValidMessage {
        channel: normalized.expect("a missing channel was rejected above"),
        recipient,
        event,
        locale: normalize_locale(locale),
    })
}

fn validate_payload(payload: &Value) -> Result<Value, ApiProblem> {
    match payload {
        Value::Null => Ok(json!({})),
        Value::Object(_) => Ok(payload.clone()),
        _ => Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            HashMap::from([(
                "payload".to_string(),
                "Send the template values as a JSON object.".to_string(),
            )]),
        )),
    }
}

fn no_template(event: &str) -> ApiProblem {
    problem_fields(
        422,
        "validation_error",
        "Check the marked fields.",
        HashMap::from([(
            "event".to_string(),
            format!("No active template is configured for {event}."),
        )]),
    )
}

async fn list_outbox(
    State(state): State<AppState>,
    session_user: SessionUser,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let status = query
        .get("status")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let rows = query_outbox(state.store.conn(), status.as_deref())
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(200, &json!({ "items": rows })))
}

async fn send(
    State(state): State<AppState>,
    session_user: SessionUser,
    JsonBody { payload: input, .. }: JsonBody<SendRequest>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let message = validate_message(
        &input.channel,
        &input.recipient,
        &input.event,
        &input.locale,
    )?;
    let payload = validate_payload(&input.payload)?;

    let conn = state.store.conn();
    let template = find_template(conn, message.channel, &message.event, &message.locale)
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(|| no_template(&message.event))?;
    let row = insert_outbox(
        conn,
        message.channel,
        &message.recipient,
        Some(&template.id),
        &payload,
    )
    .await
    .map_err(|_| internal_error())?;
    Ok(json_response(201, &row))
}

async fn dispatch(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let (sent, failed, results) = dispatch_pending(&state.store).await?;
    Ok(json_response(
        200,
        &json!({ "sent": sent, "failed": failed, "results": results }),
    ))
}

pub async fn dispatch_pending(store: &Store) -> Result<(i64, i64, Vec<Value>), ApiProblem> {
    let _guard = DISPATCH_LOCK.lock().await;
    let conn = store.conn();
    let pending = pending_messages(conn).await.map_err(|_| internal_error())?;
    let client = reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .build()
        .map_err(|_| internal_error())?;
    let providers = Providers::from_env();

    let mut sent = 0_i64;
    let mut failed = 0_i64;
    let mut results = Vec::with_capacity(pending.len());
    for message in pending {
        let subject = render(&message.subject, &message.payload);
        let body = render(&message.body, &message.payload);
        let outcome = if body.trim().is_empty() {
            Err("No notification template is attached.".to_string())
        } else {
            deliver(&client, &providers, &message, &subject, &body).await
        };

        let attempts = message.attempts + 1;
        let (status, error, sent_at, scheduled_at) = match outcome {
            Ok(()) => {
                sent += 1;
                ("sent", String::new(), now_iso(), String::new())
            }
            Err(error) => {
                failed += 1;
                let error = truncate(&error, MAX_ERROR_CHARS);
                if attempts < MAX_ATTEMPTS {
                    ("pending", error, String::new(), retry_at(attempts))
                } else {
                    ("failed", error, String::new(), String::new())
                }
            }
        };
        finish_message(
            conn,
            &message.id,
            attempts,
            status,
            &error,
            &sent_at,
            &scheduled_at,
        )
        .await
        .map_err(|_| internal_error())?;
        results.push(json!({
            "id": message.id,
            "channel": message.channel,
            "recipient": message.recipient,
            "status": status,
            "error": error,
        }));
    }

    Ok((sent, failed, results))
}

async fn list_templates(
    State(state): State<AppState>,
    session_user: SessionUser,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;
    let templates = query_templates(state.store.conn())
        .await
        .map_err(|_| internal_error())?;
    Ok(json_response(200, &json!({ "items": templates })))
}

async fn create_template(
    State(state): State<AppState>,
    session_user: SessionUser,
    JsonBody { payload: input, .. }: JsonBody<CreateTemplateRequest>,
) -> Result<Response, ApiProblem> {
    let _current = admin_user(&state, session_user.id()).await?;
    ensure_plugin(&state)?;

    let mut fields = HashMap::new();
    let channel = normalize_channel(&input.channel);
    if channel.is_none() {
        fields.insert(
            "channel".to_string(),
            "Choose email, sms or whatsapp.".to_string(),
        );
    }
    let event = input.event.trim().to_string();
    if event.is_empty() {
        fields.insert("event".to_string(), "Choose an event.".to_string());
    }
    let body = input.body.trim().to_string();
    if body.is_empty() {
        fields.insert("body".to_string(), "Enter the message body.".to_string());
    }
    if !fields.is_empty() {
        return Err(problem_fields(
            422,
            "validation_error",
            "Check the marked fields.",
            fields,
        ));
    }

    let template = Template {
        id: new_id("tpl"),
        channel: channel
            .expect("a missing channel was rejected above")
            .to_string(),
        event,
        locale: normalize_locale(&input.locale),
        subject: input.subject.trim().to_string(),
        body,
        provider_template: input.provider_template.trim().to_string(),
        active: input.active.unwrap_or(true),
    };
    insert_template(state.store.conn(), &template).await?;
    Ok(json_response(201, &template))
}

/// Queues one message for another module. The template is attached when one is
/// configured; dispatch reports a missing template on the row instead of
/// failing the caller's business flow.
pub async fn enqueue(
    store: &Store,
    channel: &str,
    recipient: &str,
    event: &str,
    locale: &str,
    payload: &Value,
) -> Result<String, ApiProblem> {
    let message = validate_message(channel, recipient, event, locale)?;
    let payload = validate_payload(payload)?;
    let conn = store.conn();
    let template_id = find_template(conn, message.channel, &message.event, &message.locale)
        .await
        .map_err(|_| internal_error())?
        .map(|template| template.id);
    let row = insert_outbox(
        conn,
        message.channel,
        &message.recipient,
        template_id.as_deref(),
        &payload,
    )
    .await
    .map_err(|_| internal_error())?;
    Ok(row.id)
}

async fn find_template(
    conn: &Connection,
    channel: &str,
    event: &str,
    locale: &str,
) -> Result<Option<Template>, StoreError> {
    if let Some(template) = query_template(conn, channel, event, locale).await? {
        return Ok(Some(template));
    }
    if locale == "en" {
        return Ok(None);
    }
    query_template(conn, channel, event, "en").await
}

async fn query_template(
    conn: &Connection,
    channel: &str,
    event: &str,
    locale: &str,
) -> Result<Option<Template>, StoreError> {
    let mut rows = conn
        .query(
            "SELECT id, channel, event, locale, subject, body, provider_template, active
             FROM storeops_notification_templates
             WHERE channel = ? AND event = ? AND locale = ? AND active = 1",
            params![channel, event, locale],
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    Ok(Some(scan_template(&row)?))
}

async fn query_templates(conn: &Connection) -> Result<Vec<Template>, StoreError> {
    let mut rows = conn
        .query(
            "SELECT id, channel, event, locale, subject, body, provider_template, active
             FROM storeops_notification_templates
             ORDER BY channel, event, locale",
            (),
        )
        .await?;
    let mut templates = Vec::new();
    while let Some(row) = rows.next().await? {
        templates.push(scan_template(&row)?);
    }
    Ok(templates)
}

fn scan_template(row: &Row) -> Result<Template, StoreError> {
    let active: i64 = row.get(7)?;
    Ok(Template {
        id: row.get(0)?,
        channel: row.get(1)?,
        event: row.get(2)?,
        locale: row.get(3)?,
        subject: row.get(4)?,
        body: row.get(5)?,
        provider_template: row.get(6)?,
        active: active != 0,
    })
}

async fn insert_template(conn: &Connection, template: &Template) -> Result<(), ApiProblem> {
    let result = conn
        .execute(
            "INSERT INTO storeops_notification_templates
             (id, channel, event, locale, subject, body, provider_template, active)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                template.id.clone(),
                template.channel.clone(),
                template.event.clone(),
                template.locale.clone(),
                template.subject.clone(),
                template.body.clone(),
                template.provider_template.clone(),
                if template.active { 1_i64 } else { 0_i64 }
            ],
        )
        .await;
    match result {
        Ok(_) => Ok(()),
        Err(error) => {
            if StoreError::from(error).is_unique_violation() {
                Err(problem(
                    409,
                    "conflict",
                    "A template already exists for this channel, event and locale.",
                ))
            } else {
                Err(internal_error())
            }
        }
    }
}

async fn query_outbox(
    conn: &Connection,
    status: Option<&str>,
) -> Result<Vec<OutboxRow>, StoreError> {
    let select = "SELECT id, channel, recipient, COALESCE(template_id, ''), payload, status,
                         attempts, last_error, scheduled_at, sent_at, created_at
                  FROM storeops_notification_outbox";
    let mut rows = match status {
        Some(status) => {
            conn.query(
                &format!("{select} WHERE status = ? ORDER BY created_at DESC, id DESC LIMIT {OUTBOX_LIMIT}"),
                params![status],
            )
            .await?
        }
        None => {
            conn.query(
                &format!("{select} ORDER BY created_at DESC, id DESC LIMIT {OUTBOX_LIMIT}"),
                (),
            )
            .await?
        }
    };
    let mut items = Vec::new();
    while let Some(row) = rows.next().await? {
        let mut item = scan_outbox(&row)?;
        redact_payload(&mut item.payload);
        items.push(item);
    }
    Ok(items)
}

/// Replaces sensitive values at any depth so the admin listing never shows a
/// reset token or magic link. Dispatch reads the stored payload directly.
fn redact_payload(payload: &mut Value) {
    match payload {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if SENSITIVE_PAYLOAD_KEYS.contains(&key.as_str()) {
                    *value = Value::String(REDACTED.to_string());
                } else {
                    redact_payload(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_payload(item);
            }
        }
        _ => {}
    }
}

fn scan_outbox(row: &Row) -> Result<OutboxRow, StoreError> {
    let payload: String = row.get(4)?;
    Ok(OutboxRow {
        id: row.get(0)?,
        channel: row.get(1)?,
        recipient: row.get(2)?,
        template_id: row.get(3)?,
        payload: serde_json::from_str(&payload).unwrap_or_else(|_| json!({})),
        status: row.get(5)?,
        attempts: row.get(6)?,
        last_error: row.get(7)?,
        scheduled_at: row.get(8)?,
        sent_at: row.get(9)?,
        created_at: row.get(10)?,
    })
}

async fn insert_outbox(
    conn: &Connection,
    channel: &str,
    recipient: &str,
    template_id: Option<&str>,
    payload: &Value,
) -> Result<OutboxRow, StoreError> {
    let row = OutboxRow {
        id: new_id("ntf"),
        channel: channel.to_string(),
        recipient: recipient.to_string(),
        template_id: template_id.unwrap_or_default().to_string(),
        payload: payload.clone(),
        status: "pending".to_string(),
        attempts: 0,
        last_error: String::new(),
        scheduled_at: now_iso(),
        sent_at: String::new(),
        created_at: now_iso(),
    };
    conn.execute(
        "INSERT INTO storeops_notification_outbox
         (id, channel, recipient, template_id, payload, status, attempts, last_error,
          scheduled_at, sent_at, created_at)
         VALUES (?, ?, ?, ?, ?, 'pending', 0, '', ?, '', ?)",
        params![
            row.id.clone(),
            row.channel.clone(),
            row.recipient.clone(),
            template_id.map(str::to_string),
            row.payload.to_string(),
            row.scheduled_at.clone(),
            row.created_at.clone()
        ],
    )
    .await?;
    Ok(row)
}

async fn pending_messages(conn: &Connection) -> Result<Vec<PendingMessage>, StoreError> {
    let mut rows = conn
        .query(
            "SELECT o.id, o.channel, o.recipient, o.payload, o.attempts,
                    COALESCE(t.subject, ''), COALESCE(t.body, ''),
                    COALESCE(t.provider_template, ''), COALESCE(t.locale, 'en')
             FROM storeops_notification_outbox o
             LEFT JOIN storeops_notification_templates t ON t.id = o.template_id
             WHERE o.status = 'pending' AND o.scheduled_at <= ?
             ORDER BY o.scheduled_at, o.id
             LIMIT ?",
            params![now_iso(), DISPATCH_LIMIT],
        )
        .await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        let payload: String = row.get(3)?;
        pending.push(PendingMessage {
            id: row.get(0)?,
            channel: row.get(1)?,
            recipient: row.get(2)?,
            payload: serde_json::from_str(&payload).unwrap_or_else(|_| json!({})),
            attempts: row.get(4)?,
            subject: row.get(5)?,
            body: row.get(6)?,
            provider_template: row.get(7)?,
            locale: row.get(8)?,
        });
    }
    Ok(pending)
}

async fn finish_message(
    conn: &Connection,
    id: &str,
    attempts: i64,
    status: &str,
    error: &str,
    sent_at: &str,
    scheduled_at: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE storeops_notification_outbox
         SET status = ?, attempts = ?, last_error = ?, sent_at = ?,
             scheduled_at = CASE WHEN ? = '' THEN scheduled_at ELSE ? END
         WHERE id = ?",
        params![
            status,
            attempts,
            error,
            sent_at,
            scheduled_at,
            scheduled_at,
            id
        ],
    )
    .await?;
    Ok(())
}

pub const MAX_ATTEMPTS: i64 = 5;

/// Seconds before the next attempt: 1 minute, 5 minutes, 15 minutes, 1 hour.
#[must_use]
pub fn backoff_seconds(attempts: i64) -> i64 {
    match attempts {
        1 => 60,
        2 => 300,
        3 => 900,
        _ => 3_600,
    }
}

/// The RFC 3339 instant of the next attempt after the given attempt count.
#[must_use]
pub fn retry_at(attempts: i64) -> String {
    (Utc::now() + chrono::Duration::seconds(backoff_seconds(attempts)))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

async fn deliver(
    client: &reqwest::Client,
    providers: &Providers,
    message: &PendingMessage,
    subject: &str,
    body: &str,
) -> Result<(), String> {
    match message.channel.as_str() {
        "whatsapp" => {
            send_whatsapp(
                client,
                providers,
                &message.recipient,
                body,
                &message.provider_template,
                &message.locale,
            )
            .await
        }
        "email" => send_email(client, providers, &message.recipient, subject, body).await,
        "sms" => send_sms(client, providers, &message.recipient, body).await,
        other => Err(format!("Unknown notification channel: {other}")),
    }
}

/// The Cloud API body. A configured template is sent as a template message in
/// the recipient's language; without one the rendered text is sent as-is.
fn whatsapp_payload(recipient: &str, body: &str, template_name: &str, locale: &str) -> Value {
    if template_name.is_empty() {
        return json!({
            "messaging_product": "whatsapp",
            "to": recipient,
            "type": "text",
            "text": { "body": body },
        });
    }
    json!({
        "messaging_product": "whatsapp",
        "to": recipient,
        "type": "template",
        "template": {
            "name": template_name,
            "language": { "code": normalize_locale(locale) },
            "components": [{
                "type": "body",
                "parameters": [{ "type": "text", "text": body }]
            }]
        }
    })
}

async fn send_whatsapp(
    client: &reqwest::Client,
    providers: &Providers,
    recipient: &str,
    body: &str,
    provider_template: &str,
    locale: &str,
) -> Result<(), String> {
    if providers.whatsapp_phone_id.is_empty() || providers.whatsapp_token.is_empty() {
        return Err("WhatsApp is not configured.".to_string());
    }
    let template_name = if provider_template.trim().is_empty() {
        providers.whatsapp_template.as_str()
    } else {
        provider_template.trim()
    };
    let payload = whatsapp_payload(recipient, body, template_name, locale);
    let response = client
        .post(format!(
            "https://graph.facebook.com/v22.0/{}/messages",
            providers.whatsapp_phone_id
        ))
        .bearer_auth(&providers.whatsapp_token)
        .json(&payload)
        .send()
        .await
        .map_err(|error| format!("WhatsApp request failed: {error}"))?;
    check_response(response, "WhatsApp").await
}

async fn send_email(
    client: &reqwest::Client,
    providers: &Providers,
    recipient: &str,
    subject: &str,
    body: &str,
) -> Result<(), String> {
    if providers.email_api_key.is_empty() {
        return Err("Email is not configured.".to_string());
    }
    let payload = json!({
        "from": providers.email_from,
        "to": recipient,
        "subject": subject,
        "html": body,
    });
    let response = client
        .post("https://api.resend.com/emails")
        .bearer_auth(&providers.email_api_key)
        .json(&payload)
        .send()
        .await
        .map_err(|error| format!("Email request failed: {error}"))?;
    check_response(response, "Email").await
}

async fn send_sms(
    client: &reqwest::Client,
    providers: &Providers,
    recipient: &str,
    body: &str,
) -> Result<(), String> {
    if providers.sms_url.is_empty() {
        return Err("SMS is not configured.".to_string());
    }
    let payload = json!({ "to": recipient, "message": body });
    let response = client
        .post(&providers.sms_url)
        .bearer_auth(&providers.sms_token)
        .json(&payload)
        .send()
        .await
        .map_err(|error| format!("SMS request failed: {error}"))?;
    check_response(response, "SMS").await
}

async fn check_response(response: reqwest::Response, provider: &str) -> Result<(), String> {
    if response.status().is_success() {
        return Ok(());
    }
    let status = response.status();
    let detail = response.text().await.unwrap_or_default();
    let detail = truncate(detail.trim(), 300);
    if detail.is_empty() {
        Err(format!("{provider} returned {status}."))
    } else {
        Err(format!("{provider} returned {status}: {detail}"))
    }
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_validation_accepts_only_supported_channels() {
        assert_eq!(normalize_channel(" WhatsApp "), Some("whatsapp"));
        assert_eq!(normalize_channel("EMAIL"), Some("email"));
        assert_eq!(normalize_channel("sms"), Some("sms"));
        assert_eq!(normalize_channel("fax"), None);
        assert_eq!(normalize_channel(""), None);
    }

    #[test]
    fn message_validation_marks_every_bad_field() {
        let problem = validate_message("fax", "", "", "").expect_err("invalid message");
        assert_eq!(problem.status.as_u16(), 422);
        let fields = problem.fields.expect("fields");
        assert!(fields.contains_key("channel"));
        assert!(fields.contains_key("recipient"));
        assert!(fields.contains_key("event"));

        let problem =
            validate_message("email", "not-an-email", "welcome", "en").expect_err("invalid email");
        assert!(problem.fields.expect("fields").contains_key("recipient"));
    }

    #[test]
    fn valid_message_is_normalized() {
        let message = validate_message(" WhatsApp ", " 213555000111 ", " order.paid ", " FR ")
            .expect("valid message");
        assert_eq!(message.channel, "whatsapp");
        assert_eq!(message.recipient, "213555000111");
        assert_eq!(message.event, "order.paid");
        assert_eq!(message.locale, "fr");
        assert_eq!(normalize_locale(""), "en");
    }

    #[test]
    fn payload_must_be_an_object() {
        assert_eq!(validate_payload(&Value::Null).expect("null"), json!({}));
        assert_eq!(
            validate_payload(&json!({"name": "Amina"})).expect("object"),
            json!({"name": "Amina"})
        );
        let problem = validate_payload(&json!(["Amina"])).expect_err("array");
        assert!(problem.fields.expect("fields").contains_key("payload"));
    }

    #[test]
    fn placeholders_render_from_the_payload() {
        let payload = json!({"name": "Amina", "count": 2, "total": 1250, "missing": null});
        assert_eq!(
            render(
                "Hi {{name}}, {{ count }} items for {{total}} DZD.",
                &payload
            ),
            "Hi Amina, 2 items for 1250 DZD."
        );
        assert_eq!(
            render("{{missing}}|{{absent}}|{{name}}", &payload),
            "||Amina"
        );
        assert_eq!(render("no placeholders", &payload), "no placeholders");
        assert_eq!(render("broken {{name", &payload), "broken {{name");
        assert_eq!(render("{{name}}", &Value::Null), "{{name}}");
    }

    #[test]
    fn outbox_listing_redacts_tokens_and_links() {
        let mut payload = json!({
            "name": "Amina",
            "token": "reset-secret",
            "link": "https://example.com/reset?token=reset-secret",
            "nested": { "token": "inner-secret", "keep": "value" },
            "items": [{ "link": "https://example.com/x" }],
        });
        redact_payload(&mut payload);
        assert_eq!(
            payload,
            json!({
                "name": "Amina",
                "token": REDACTED,
                "link": REDACTED,
                "nested": { "token": REDACTED, "keep": "value" },
                "items": [{ "link": REDACTED }],
            })
        );
    }

    #[test]
    fn whatsapp_template_uses_the_row_locale() {
        let payload = whatsapp_payload("213555000111", "Bonjour", "order_created", "fr");
        assert_eq!(
            payload["template"]["language"]["code"],
            Value::String("fr".to_string())
        );
        assert_eq!(payload["type"], "template");

        let payload = whatsapp_payload("213555000111", "Hello", "order_created", "");
        assert_eq!(payload["template"]["language"]["code"], "en");

        let payload = whatsapp_payload("213555000111", "Hello", "", "fr");
        assert_eq!(payload["type"], "text");
        assert_eq!(payload["text"]["body"], "Hello");
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn retry_backoff_grows_and_caps_at_one_hour() {
        assert_eq!(backoff_seconds(1), 60);
        assert_eq!(backoff_seconds(2), 300);
        assert_eq!(backoff_seconds(3), 900);
        assert_eq!(backoff_seconds(4), 3_600);
        assert_eq!(backoff_seconds(5), 3_600);
    }

    #[test]
    fn retry_time_is_in_the_future() {
        let retry = retry_at(1);
        assert!(retry > now_iso());
    }
}
