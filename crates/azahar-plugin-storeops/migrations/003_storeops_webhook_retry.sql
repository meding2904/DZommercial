ALTER TABLE storeops_webhook_deliveries ADD COLUMN next_attempt_at TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_storeops_webhook_next_attempt
    ON storeops_webhook_deliveries(status, next_attempt_at);
