//! Request language resolution for handlers and plugins.

use std::convert::Infallible;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use azahar_plugins::Language;

pub const LANGUAGE_HEADER: &str = "x-azahar-language";
pub const LANGUAGE_QUERY: &str = "lang";
pub const LANGUAGE_COOKIE: &str = "azahar_locale";

/// Resolves the request language in explicit preference order:
/// `X-Azahar-Language`, `?lang=`, the `azahar_locale` cookie, then
/// `Accept-Language`.
#[must_use]
pub fn resolve_language(headers: &HeaderMap, query: Option<&str>) -> Language {
    if let Some(language) = headers
        .get(LANGUAGE_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(Language::from_tag)
    {
        return language;
    }
    if let Some(language) = query.and_then(query_language) {
        return language;
    }
    if let Some(language) = cookie_language(headers) {
        return language;
    }
    accept_language(headers).unwrap_or_default()
}

/// Sources the request language can come from: each one changes the response,
/// so caches must key on all of them.
const VARY_HEADERS: [&str; 3] = ["Accept-Language", "X-Azahar-Language", "Cookie"];

/// Attaches the resolved language to the request extensions and reports it in
/// the `Content-Language` response header.
pub async fn attach_language(mut request: Request, next: Next) -> Response {
    let language = resolve_language(request.headers(), request.uri().query());
    request.extensions_mut().insert(language);
    let mut response = next.run(request).await;
    if let Ok(value) = HeaderValue::from_str(language.code()) {
        response
            .headers_mut()
            .insert(header::CONTENT_LANGUAGE, value);
    }
    extend_vary(&mut response);
    response
}

/// Adds every language source to `Vary`, keeping values an inner layer already
/// listed and never repeating one.
fn extend_vary(response: &mut Response) {
    let mut values: Vec<String> = response
        .headers()
        .get_all(header::VARY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    if values.iter().any(|value| value == "*") {
        return;
    }
    for needed in VARY_HEADERS {
        if !values
            .iter()
            .any(|value| value.eq_ignore_ascii_case(needed))
        {
            values.push(needed.to_string());
        }
    }
    let Ok(value) = HeaderValue::from_str(&values.join(", ")) else {
        return;
    };
    response.headers_mut().remove(header::VARY);
    response.headers_mut().append(header::VARY, value);
}

/// Extractor for a handler or plugin route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentLanguage(pub Language);

impl<S> FromRequestParts<S> for CurrentLanguage
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<Language>()
                .copied()
                .unwrap_or_default(),
        ))
    }
}

fn query_language(query: &str) -> Option<Language> {
    url::form_urlencoded::parse(query.as_bytes()).find_map(|(key, value)| {
        (key == LANGUAGE_QUERY)
            .then(|| Language::from_tag(&value))
            .flatten()
    })
}

fn cookie_language(headers: &HeaderMap) -> Option<Language> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(raw) = raw.to_str() else { continue };
        for pair in raw.split(';') {
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if name.trim() == LANGUAGE_COOKIE
                && let Some(language) = Language::from_tag(value.trim())
            {
                return Some(language);
            }
        }
    }
    None
}

fn accept_language(headers: &HeaderMap) -> Option<Language> {
    let raw = headers.get(header::ACCEPT_LANGUAGE)?.to_str().ok()?;
    let mut candidates: Vec<(f32, Language)> = Vec::new();
    for part in raw.split(',') {
        let mut pieces = part.trim().split(';');
        let Some(tag) = pieces.next() else { continue };
        let Some(language) = Language::from_tag(tag) else {
            continue;
        };
        let quality = pieces
            .find_map(|piece| {
                piece
                    .trim()
                    .strip_prefix("q=")
                    .and_then(|value| value.parse::<f32>().ok())
            })
            .unwrap_or(1.0);
        candidates.push((quality, language));
    }
    candidates.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates.first().map(|(_, language)| *language)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::HeaderValue;
    use axum::routing::get;
    use tower::ServiceExt;

    async fn language_handler(CurrentLanguage(language): CurrentLanguage) -> &'static str {
        language.code()
    }

    #[test]
    fn explicit_header_wins_over_every_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert(LANGUAGE_HEADER, HeaderValue::from_static("ar"));
        headers.insert(header::ACCEPT_LANGUAGE, HeaderValue::from_static("fr"));
        assert_eq!(
            resolve_language(&headers, Some("lang=fr")),
            Language::Arabic
        );
    }

    #[test]
    fn query_cookie_and_accept_language_are_fallbacks() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("azahar_locale=fr"));
        headers.insert(header::ACCEPT_LANGUAGE, HeaderValue::from_static("en"));
        assert_eq!(
            resolve_language(&headers, Some("lang=ar")),
            Language::Arabic
        );

        headers.remove(header::COOKIE);
        headers.insert(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("fr-DZ,fr;q=0.9,en;q=0.8"),
        );
        assert_eq!(resolve_language(&headers, None), Language::French);
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        let headers = HeaderMap::new();
        assert_eq!(
            resolve_language(&headers, Some("lang=de")),
            Language::English
        );
    }

    #[test]
    fn quality_values_choose_the_best_supported_language() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("de;q=1.0, ar;q=0.8, fr;q=0.5"),
        );
        assert_eq!(resolve_language(&headers, None), Language::Arabic);
    }

    #[tokio::test]
    async fn middleware_attaches_the_language_for_extractors() {
        let app = Router::new()
            .route("/", get(language_handler))
            .layer(axum::middleware::from_fn(attach_language));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::ACCEPT_LANGUAGE, "ar-DZ")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(
            response.headers().get(header::CONTENT_LANGUAGE),
            Some(&HeaderValue::from_static("ar"))
        );
        let body = axum::body::to_bytes(response.into_body(), 16)
            .await
            .expect("body");
        assert_eq!(&body[..], b"ar");
    }

    #[tokio::test]
    async fn vary_lists_every_language_source_once() {
        use axum::response::IntoResponse;

        async fn vary_handler() -> Response {
            let mut response = "ok".into_response();
            response
                .headers_mut()
                .append(header::VARY, HeaderValue::from_static("Accept-Language"));
            response
        }

        let app = Router::new()
            .route("/", get(vary_handler))
            .layer(axum::middleware::from_fn(attach_language));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let values: Vec<String> = response
            .headers()
            .get_all(header::VARY)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(|value| value.trim().to_ascii_lowercase())
            .collect();
        assert_eq!(
            values,
            vec!["accept-language", "x-azahar-language", "cookie"]
        );
    }
}
