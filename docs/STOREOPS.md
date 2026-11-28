# Store operations plugin

`azahar-plugin-storeops` adds the post-order operating layer: COD confirmation, returns and exchanges, coupons, reviews, customer addresses, password reset, email verification, admin 2FA enrollment, notifications, webhooks, API keys, analytics, search and courier labels.

The plugin is registered in `crates/azahar-api/src/main.rs` and mounted with `storeops_routes()`. Its migration lives in `crates/azahar-plugin-storeops/migrations/001_storeops.sql`; the order discount columns and `users.email_verified` live in the core migration `012_storeops_core.sql`.

## Schema

| Table | Purpose |
|---|---|
| `storeops_cod_confirmations` | Confirmation state, attempts, risk score and flags per order |
| `storeops_returns`, `storeops_return_items` | RMA header and lines |
| `storeops_promotions`, `storeops_coupon_redemptions` | Coupon rules and redemptions |
| `storeops_reviews` | Product reviews with moderation status |
| `storeops_addresses` | Customer address book |
| `storeops_auth_tokens` | Password reset and email verification tokens |
| `storeops_admin_2fa` | TOTP secret and enabled flag per admin |
| `storeops_notification_templates`, `storeops_notification_outbox` | Message templates and delivery queue |
| `storeops_webhook_endpoints`, `storeops_webhook_deliveries` | Signed webhook subscriptions and attempts |
| `storeops_api_keys` | Hashed API keys and scopes |
| `storeops_analytics_events` | Storefront events and attribution fields |
| `storeops_search_synonyms` | Query expansion table |
| `storeops_courier_labels`, `storeops_courier_manifests` | Printable labels and manifests |
| `storeops_worker_state` | Order event cursor for the background dispatcher |

## Routes

All admin routes require an admin session. COD and returns also accept staff (`admin` or `employee`). Public routes have no session requirement.

### COD

| Method | Path | Notes |
|---|---|---|
| GET | `/api/plugins/storeops/admin/cod/queue?status=&limit=` | Confirmation queue |
| GET | `/api/plugins/storeops/admin/cod/orders/{id}` | Order plus confirmation, created lazily |
| PATCH | `/api/plugins/storeops/admin/cod/orders/{id}` | `{status, note}`, status `pending`, `confirmed`, `refused` or `unreachable` |
| POST | `/api/plugins/storeops/admin/cod/orders/{id}/risk` | Duplicate-phone and duplicate-address risk |

### Returns

| Method | Path | Notes |
|---|---|---|
| GET | `/api/plugins/storeops/admin/returns?status=` | List returns |
| GET | `/api/plugins/storeops/admin/returns/{id}` | Return and items |
| POST | `/api/plugins/storeops/admin/returns` | Create from order items |
| PATCH | `/api/plugins/storeops/admin/returns/{id}` | Move status; `restocked` increments stock once |
| GET | `/api/account/returns` | Current customer's returns |

Allowed transitions: `requested -> approved|rejected|cancelled`, `approved -> in_transit|cancelled`, `in_transit -> received|cancelled`, `received -> restocked`.

### Promotions and reviews

| Method | Path | Notes |
|---|---|---|
| GET/POST | `/api/plugins/storeops/admin/promotions` | List and create |
| PATCH/DELETE | `/api/plugins/storeops/admin/promotions/{id}` | Update and deactivate |
| POST | `/api/plugins/storeops/coupons/validate` | Public quote for a code and subtotal |
| GET/POST | `/api/plugins/storeops/products/{product_id}/reviews` | Public list, signed-in create |
| GET | `/api/plugins/storeops/admin/reviews?status=` | Moderation queue |
| PATCH | `/api/plugins/storeops/admin/reviews/{id}` | Approve or reject |

Checkout accepts `coupon_code`. The intake validates the code inside the write transaction, stores `discount_cents` and `coupon_code` on the order, and increments the redemption counter.

### Accounts and security

| Method | Path | Notes |
|---|---|---|
| GET/POST | `/api/account/addresses` | Address book |
| PATCH/DELETE | `/api/account/addresses/{id}` | Update or remove |
| POST | `/api/auth/password/forgot` | Always `202`, queues an email |
| POST | `/api/auth/password/reset` | Token plus new password |
| POST | `/api/auth/email/verify/request` | Queue a verification email |
| POST | `/api/auth/email/verify` | Mark the email verified |
| POST | `/api/plugins/storeops/admin/2fa/setup` | Generate a sealed TOTP secret |
| POST | `/api/plugins/storeops/admin/2fa/enable` | Verify the first code and enable |
| POST | `/api/auth/2fa/verify` | Complete a login that returned `two_factor_required` |
| POST | `/api/account/orders/{id}/reorder` | Current prices and availability for a past order |

Password reset and email verification tokens are stored as SHA-256 hashes. The TOTP secret is sealed with `PLUGIN_SECRET_KEY`. `AZAHAR_DEV_AUTH_TOKENS=1` returns the reset token in the response for local tests.

### Notifications, webhooks and analytics

| Method | Path | Notes |
|---|---|---|
| GET | `/api/plugins/storeops/admin/notifications/outbox?status=` | Delivery queue |
| POST | `/api/plugins/storeops/admin/notifications/send` | Queue one message |
| POST | `/api/plugins/storeops/admin/notifications/dispatch` | Send pending messages |
| GET/POST | `/api/plugins/storeops/admin/notifications/templates` | Templates |
| GET/POST | `/api/plugins/storeops/admin/webhooks` | Signed webhook endpoints |
| DELETE | `/api/plugins/storeops/admin/webhooks/{id}` | Deactivate |
| POST | `/api/plugins/storeops/admin/webhooks/{id}/test` | Queue a test delivery |
| POST | `/api/plugins/storeops/admin/webhooks/dispatch` | Send pending deliveries |
| GET/POST | `/api/plugins/storeops/admin/api-keys` | Create or list keys |
| DELETE | `/api/plugins/storeops/admin/api-keys/{id}` | Deactivate a key |
| GET | `/api/plugins/storeops/api/whoami` | Bearer key identity |
| POST | `/api/plugins/storeops/events` | Public analytics event |
| GET | `/api/plugins/storeops/admin/analytics/summary?days=30` | Event and UTM totals |

Webhook deliveries are signed with `X-Azahar-Signature: sha256=<hex>` over the raw body. API keys are `azk_<32 hex>` and only their hash is stored.

### Search and courier

| Method | Path | Notes |
|---|---|---|
| GET | `/api/plugins/storeops/search?q=&limit=` | Ranked product search with synonyms |
| GET | `/api/plugins/storeops/admin/courier/rates?wilaya=&delivery_type=` | Compares the dzship table with the configured partner adapter |
| POST | `/api/plugins/storeops/admin/orders/{id}/label` | Printable label |
| GET | `/api/plugins/storeops/admin/courier/labels?order_id=` | Label list |
| GET/POST | `/api/plugins/storeops/admin/courier/manifests` | List or create a manifest |
| POST | `/api/plugins/storeops/admin/courier/manifests/{id}/close` | Close a manifest |
| GET | `/api/plugins/storeops/tracking/{number}` | Public tracking without PII |

## Providers

The background worker runs every 10 seconds from `azahar-api` and:

1. Queues `order_created` WhatsApp/email messages and `order.created` webhooks for new orders.
2. Sends pending notifications.
3. Sends pending webhook deliveries.

Provider environment:

| Variable | Used for |
|---|---|
| `AZAHAR_WHATSAPP_PHONE_ID` | WhatsApp Cloud API phone number id |
| `AZAHAR_WHATSAPP_TOKEN` | WhatsApp Cloud API bearer token |
| `AZAHAR_WHATSAPP_TEMPLATE` | Optional approved template name; when set, messages use a template with one body parameter |
| `AZAHAR_EMAIL_API_KEY` | Resend API key |
| `AZAHAR_EMAIL_FROM` | Sender address |
| `AZAHAR_SMS_URL` | SMS HTTP endpoint |
| `AZAHAR_SMS_TOKEN` | SMS bearer token |
| `AZAHAR_COURIER_RATE_URL` | Optional second rate adapter; answers `{"amount_cents":650,"eta_days":3}` for `?wilaya=&delivery_type=` |

A failed message is retried after 1 minute, 5 minutes, 15 minutes, then hourly, up to five attempts. After that it stays `failed` so a bad configuration does not retry forever; the admin dispatch endpoint can be used after fixing it. The outbox also honours `provider_template` on each template, so WhatsApp can use a different approved template per event. When that field is empty, `AZAHAR_WHATSAPP_TEMPLATE` is the fallback, then plain text.

## Limits

- Courier rates compare the dzship flat table with one configured HTTP partner adapter. Carrier-specific label formats and more adapters are the next step.
- Admin 2FA is enforced at login; the admin sign-in page asks for the authenticator code.
- Reviews are moderated and rendered on the product page; the review submission form is not wired yet.
- Search uses indexed `LIKE` ranking, not a full-text index.
- The reorder endpoint returns priced lines and the account page adds them to the bag.
