# Deprecated: Go API

Status: deprecated and frozen.

The maintained API is the Rust workspace:

- `crates/azahar-api` for the binary
- `crates/azahar-httpapi` for routing, middleware and handlers
- `crates/azahar-store` for SQL and order writes
- `crates/azahar-plugin-*` for plugins

This Go tree is kept only as the differential oracle and as the source of the parity
fixtures. It answers `oracle-*` requests and is started by the `go-oracle-seam` and
`oracle-diff` targets. It does not receive new features.

Bug fixes are accepted only when a differential test cannot run without them. Remove the
tree after the oracle suites in `crates/*/tests/differential*.rs` are retired and
`MIGRATION.md` is archived.
