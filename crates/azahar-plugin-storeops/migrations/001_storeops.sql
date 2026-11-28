CREATE TABLE IF NOT EXISTS storeops_cod_confirmations (
    order_id TEXT PRIMARY KEY REFERENCES orders(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    risk_score INTEGER NOT NULL DEFAULT 0,
    risk_flags TEXT NOT NULL DEFAULT '[]',
    note TEXT NOT NULL DEFAULT '',
    confirmed_by TEXT,
    confirmed_at TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_returns (
    id TEXT PRIMARY KEY,
    order_id TEXT NOT NULL REFERENCES orders(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'requested',
    reason TEXT NOT NULL DEFAULT '',
    resolution TEXT NOT NULL DEFAULT 'refund',
    refund_cents INTEGER NOT NULL DEFAULT 0,
    note TEXT NOT NULL DEFAULT '',
    created_by TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_return_items (
    id TEXT PRIMARY KEY,
    return_id TEXT NOT NULL REFERENCES storeops_returns(id) ON DELETE CASCADE,
    order_item_id TEXT NOT NULL,
    product_id TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    restock INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS storeops_promotions (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'percent',
    value INTEGER NOT NULL DEFAULT 0,
    min_subtotal_cents INTEGER NOT NULL DEFAULT 0,
    code TEXT NOT NULL UNIQUE,
    active INTEGER NOT NULL DEFAULT 1,
    starts_at TEXT NOT NULL DEFAULT '',
    ends_at TEXT NOT NULL DEFAULT '',
    usage_limit INTEGER NOT NULL DEFAULT 0,
    used_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_coupon_redemptions (
    id TEXT PRIMARY KEY,
    promotion_id TEXT NOT NULL REFERENCES storeops_promotions(id) ON DELETE CASCADE,
    order_id TEXT NOT NULL,
    user_id TEXT,
    amount_cents INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_reviews (
    id TEXT PRIMARY KEY,
    product_id TEXT NOT NULL,
    order_id TEXT,
    user_id TEXT,
    author TEXT NOT NULL,
    rating INTEGER NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_addresses (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    phone TEXT NOT NULL,
    address TEXT NOT NULL,
    wilaya_code INTEGER NOT NULL,
    commune_name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_auth_tokens (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TEXT NOT NULL,
    used_at TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_notification_templates (
    id TEXT PRIMARY KEY,
    channel TEXT NOT NULL,
    event TEXT NOT NULL,
    locale TEXT NOT NULL DEFAULT 'en',
    subject TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    UNIQUE(channel, event, locale)
);

CREATE TABLE IF NOT EXISTS storeops_notification_outbox (
    id TEXT PRIMARY KEY,
    channel TEXT NOT NULL,
    recipient TEXT NOT NULL,
    template_id TEXT,
    payload TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT '',
    scheduled_at TEXT NOT NULL,
    sent_at TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_webhook_endpoints (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    secret TEXT NOT NULL,
    events TEXT NOT NULL DEFAULT '[]',
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_webhook_deliveries (
    id TEXT PRIMARY KEY,
    endpoint_id TEXT NOT NULL REFERENCES storeops_webhook_endpoints(id) ON DELETE CASCADE,
    event TEXT NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    delivered_at TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS storeops_api_keys (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    scopes TEXT NOT NULL DEFAULT '[]',
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    last_used_at TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS storeops_analytics_events (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    session_id TEXT NOT NULL DEFAULT '',
    user_id TEXT,
    path TEXT NOT NULL DEFAULT '',
    referrer TEXT NOT NULL DEFAULT '',
    utm_source TEXT NOT NULL DEFAULT '',
    utm_medium TEXT NOT NULL DEFAULT '',
    utm_campaign TEXT NOT NULL DEFAULT '',
    value_cents INTEGER NOT NULL DEFAULT 0,
    metadata TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_search_synonyms (
    term TEXT PRIMARY KEY,
    expansion TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_courier_labels (
    id TEXT PRIMARY KEY,
    order_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    tracking_number TEXT NOT NULL,
    label_data TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storeops_courier_manifests (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    label_count INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'open',
    created_at TEXT NOT NULL,
    closed_at TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_storeops_reviews_product ON storeops_reviews(product_id, status);
CREATE INDEX IF NOT EXISTS idx_storeops_addresses_user ON storeops_addresses(user_id);
CREATE INDEX IF NOT EXISTS idx_storeops_auth_tokens_hash ON storeops_auth_tokens(token_hash);
CREATE INDEX IF NOT EXISTS idx_storeops_notification_status ON storeops_notification_outbox(status, scheduled_at);
CREATE INDEX IF NOT EXISTS idx_storeops_webhook_status ON storeops_webhook_deliveries(status);
CREATE INDEX IF NOT EXISTS idx_storeops_analytics_name ON storeops_analytics_events(name, created_at);
CREATE INDEX IF NOT EXISTS idx_storeops_cod_status ON storeops_cod_confirmations(status);
CREATE INDEX IF NOT EXISTS idx_storeops_returns_order ON storeops_returns(order_id);

CREATE TABLE IF NOT EXISTS storeops_admin_2fa (
    user_id TEXT PRIMARY KEY,
    secret TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 0,
    recovery_codes TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT OR IGNORE INTO storeops_notification_templates
    (id, channel, event, locale, subject, body, active)
VALUES
    ('ntf_wa_order_created', 'whatsapp', 'order_created', 'en', '', 'Your order {{number}} is confirmed. Total {{total}} DZD. We will contact you before delivery.', 1),
    ('ntf_wa_cod_confirm', 'whatsapp', 'cod_confirm', 'en', '', 'Please confirm your order {{number}} for {{total}} DZD. Reply YES to confirm or NO to cancel.', 1),
    ('ntf_wa_shipped', 'whatsapp', 'shipped', 'en', '', 'Your order {{number}} has shipped with {{courier}}. Tracking: {{tracking}}.', 1),
    ('ntf_wa_delivered', 'whatsapp', 'delivered', 'en', '', 'Your order {{number}} was delivered. Thank you.', 1),
    ('ntf_email_password_reset', 'email', 'password_reset', 'en', 'Reset your password', 'Use this link to reset your password: {{link}}', 1),
    ('ntf_email_email_verify', 'email', 'email_verify', 'en', 'Verify your email', 'Use this code to verify your email: {{token}}', 1),
    ('ntf_sms_order_created', 'sms', 'order_created', 'en', '', 'Order {{number}} received. Total {{total}} DZD.', 1);

CREATE TABLE IF NOT EXISTS storeops_worker_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT OR IGNORE INTO storeops_notification_templates
    (id, channel, event, locale, subject, body, active)
VALUES
    ('ntf_email_order_created', 'email', 'order_created', 'en', 'Order {{number}} received', 'Thank you. Your order {{number}} for {{total}} DZD is being prepared.', 1);
