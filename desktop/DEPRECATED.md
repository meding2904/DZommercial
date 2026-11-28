# Deprecated: Go Wails host

Status: deprecated and frozen.

The maintained desktop host is the Rust Tauri app:

- `crates/azahar-desktop` for the host and commands
- `crates/azahar-desktop-api` for the HTTP client, session, settings and URL policy

This Go Wails tree is kept only as the oracle for the shared renderer, the `window.go.main.App`
bridge and the host-side validation rules. It does not receive new features.

The renderer in `desktop/frontend` is still the source of truth for the desktop UI. Remove
the Go host after the `differential_host` suite no longer needs the oracle and the Tauri host
covers the packaged Linux build.
