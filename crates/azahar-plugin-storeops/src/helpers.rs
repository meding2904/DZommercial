//! Shared auth, plugin-gate and time helpers for the storeops routes.

use azahar_httpapi::AppState;
use azahar_httpapi::middleware::{forbidden, internal_error, unauthorized};
use azahar_httpapi::respond::ApiProblem;
use azahar_store::{StoreError, User};
use chrono::{SecondsFormat, Utc};

use crate::PLUGIN_ID;

pub async fn admin_user(state: &AppState, session_user: Option<&str>) -> Result<User, ApiProblem> {
    let Some(user_id) = session_user else {
        return Err(unauthorized());
    };
    match state.store.user_by_id(user_id).await {
        Ok(user) if user.role == "admin" => Ok(user),
        Ok(_) => Err(forbidden()),
        Err(StoreError::NotFound) => Err(unauthorized()),
        Err(_) => Err(internal_error()),
    }
}

pub async fn staff_user(state: &AppState, session_user: Option<&str>) -> Result<User, ApiProblem> {
    let Some(user_id) = session_user else {
        return Err(unauthorized());
    };
    match state.store.user_by_id(user_id).await {
        Ok(user) if user.role == "admin" || user.role == "employee" => Ok(user),
        Ok(_) => Err(forbidden()),
        Err(StoreError::NotFound) => Err(unauthorized()),
        Err(_) => Err(internal_error()),
    }
}

pub async fn current_user(
    state: &AppState,
    session_user: Option<&str>,
) -> Result<User, ApiProblem> {
    let Some(user_id) = session_user else {
        return Err(unauthorized());
    };
    state
        .store
        .user_by_id(user_id)
        .await
        .map_err(|error| match error {
            StoreError::NotFound => unauthorized(),
            _ => internal_error(),
        })
}

pub fn ensure_plugin(state: &AppState) -> Result<(), ApiProblem> {
    let registry = state
        .plugins
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if registry.get(PLUGIN_ID).is_none() {
        return Err(azahar_httpapi::problem(404, "not_found", "Not found."));
    }
    if registry.effective_enabled(PLUGIN_ID) {
        Ok(())
    } else {
        Err(azahar_httpapi::problem(
            404,
            "not_found",
            "Plugin not found.",
        ))
    }
}

#[must_use]
pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn parse_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiProblem> {
    serde_json::from_slice(body)
        .map_err(|_| azahar_httpapi::problem(422, "validation_error", "Check the marked fields."))
}

pub async fn body_bytes(
    request: axum::extract::Request,
    limit: usize,
) -> Result<Vec<u8>, ApiProblem> {
    axum::body::to_bytes(request.into_body(), limit)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| {
            azahar_httpapi::problem(413, "payload_too_large", "The request body is too large.")
        })
}
