//! Tower/Axum security middleware enforcing exact loopback `Host`, strict
//! `Origin` allowlists, allowlisted-origin CORS
//! headers/preflights, and Bearer token authentication.

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tracing::warn;

use crate::DaemonState;
use crate::exposure::ExposureState;

const DEFAULT_ALLOWED_CORS_HEADERS: &str =
    "authorization, content-type, traceparent, tracestate, b3";

/// Default desktop origins permitted to connect to the embedded loopback daemon.
pub fn default_allowed_origins(extra_origins: &[String]) -> HashSet<String> {
    let mut set = HashSet::new();
    set.insert("tauri://localhost".to_string());
    set.insert("http://tauri.localhost".to_string());
    set.insert("https://tauri.localhost".to_string());
    if cfg!(debug_assertions) || cfg!(feature = "test-bootstrap") {
        set.insert("http://127.0.0.1:5733".to_string());
        set.insert("http://localhost:5733".to_string());
    }
    for origin in extra_origins {
        let trimmed = origin.trim();
        if !trimmed.is_empty() && trimmed != "null" {
            set.insert(trimmed.to_string());
        }
    }
    set
}

fn validate_host_header(headers: &HeaderMap, exposure: &ExposureState) -> bool {
    let Some(raw) = headers.get(header::HOST) else {
        return false;
    };
    let Ok(host) = raw.to_str() else {
        return false;
    };
    exposure.is_allowed_host(host)
}

fn validated_origin_header(headers: &HeaderMap, exposure: &ExposureState) -> Option<HeaderValue> {
    headers
        .get(header::ORIGIN)
        .filter(|raw| match raw.to_str() {
            Ok(origin) => exposure.is_allowed_origin(origin),
            Err(_) => false,
        })
        .cloned()
}

fn append_vary_origin(headers: &mut HeaderMap) {
    let has_vary_origin = headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| token.trim().eq_ignore_ascii_case("origin"));
    if !has_vary_origin {
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
}

fn attach_cors_headers(headers: &mut HeaderMap, allowed_origin: HeaderValue) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed_origin);
    append_vary_origin(headers);
}

fn path_for_log(path: &str) -> &str {
    if path.starts_with("/api/preview-tunnel/") {
        "/api/preview-tunnel/[redacted]"
    } else if path.starts_with("/api/preview-proxy/") {
        "/api/preview-proxy/[redacted]"
    } else {
        path
    }
}

fn build_preflight_response(request: &Request, allowed_origin: HeaderValue) -> Response {
    let request_headers = request.headers();
    let mut response = StatusCode::NO_CONTENT.into_response();
    let res_headers = response.headers_mut();
    res_headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed_origin);
    let methods = match request.uri().path() {
        "/api/auth/push-token" | "/api/auth/live-activity" => "POST, DELETE, OPTIONS",
        _ => "GET, POST, OPTIONS",
    };
    res_headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(methods),
    );
    let allow_headers = match request_headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        Some(requested) => requested.clone(),
        None => HeaderValue::from_static(DEFAULT_ALLOWED_CORS_HEADERS),
    };
    res_headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allow_headers);
    res_headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    res_headers.insert(
        header::VARY,
        HeaderValue::from_static(
            "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
        ),
    );
    response
}

/// Validates `Host` and strict `Origin` allowlists against the active network exposure policy,
/// answering CORS preflights and attaching allowlisted-origin CORS headers on non-upgrade HTTP
/// responses. Requests without an `Origin` header pass through without CORS headers (non-browser
/// clients and same-origin browser GETs still pass Host validation and route auth).
pub async fn host_and_origin_guard(
    State(state): State<Arc<DaemonState>>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    if !validate_host_header(headers, &state.exposure) {
        warn!(
            host = ?headers.get(header::HOST),
            expected_host = %state.expected_host,
            "rejected request with invalid Host header"
        );
        return (StatusCode::FORBIDDEN, "Invalid Host header").into_response();
    }

    // Axum has already selected the handler. A raw path prefix could also match a fallback or
    // a path whose interpretation changes after normalization.
    if request
        .extensions()
        .get::<MatchedPath>()
        .is_some_and(|path| {
            matches!(
                path.as_str(),
                crate::preview::PROXY_ROOT_PATTERN | crate::preview::PROXY_PATH_PATTERN
            )
        })
    {
        let mut origins = headers.get_all(header::ORIGIN).iter();
        let Some(origin) = origins.next() else {
            return next.run(request).await;
        };
        let host = headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok());
        let allowed = origins.next().is_none()
            && origin.to_str().is_ok_and(|value| {
                value == "null"
                    || state.exposure.is_allowed_origin(value)
                    || value.split_once("://").is_some_and(|(scheme, authority)| {
                        matches!(scheme, "http" | "https")
                            && host.is_some_and(|host| authority.eq_ignore_ascii_case(host))
                    })
            });
        if !allowed {
            return (StatusCode::FORBIDDEN, "Disallowed Origin header").into_response();
        }
        let origin = origin.clone();
        let mut response = next.run(request).await;
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            attach_cors_headers(response.headers_mut(), origin);
        }
        return response;
    }

    #[cfg(feature = "test-bootstrap")]
    if request.uri().path() == "/__test_bootstrap" {
        let maybe_origin = validated_origin_header(headers, &state.exposure);
        if request.method() == Method::OPTIONS {
            if let Some(allowed_origin) = maybe_origin {
                return build_preflight_response(&request, allowed_origin);
            }
            return StatusCode::NO_CONTENT.into_response();
        }
        let mut response = next.run(request).await;
        if let Some(allowed_origin) = maybe_origin
            && response.status() != StatusCode::SWITCHING_PROTOCOLS
        {
            attach_cors_headers(response.headers_mut(), allowed_origin);
        }
        return response;
    }

    // MCP clients (agents) are not browsers and send no `Origin`; they authenticate with a
    // per-session token inside the handler. Any `Origin` on `/mcp` marks a browser: refuse it,
    // even an allowlisted one, so a web page can never reach the agent tools.
    if request.uri().path() == "/mcp" {
        if headers.contains_key(header::ORIGIN) {
            warn!(origin = ?headers.get(header::ORIGIN), "rejected browser request to /mcp");
            return (StatusCode::FORBIDDEN, "Browser origins may not use MCP").into_response();
        }
        return next.run(request).await;
    }

    // Webhooks come from scripts and services, which send no `Origin`; the URL token is their
    // credential. A browser `Origin` is refused, so a web page cannot fire a local task.
    if request.uri().path().starts_with("/hooks/") {
        if headers.contains_key(header::ORIGIN) {
            warn!(origin = ?headers.get(header::ORIGIN), "rejected browser request to a webhook");
            return (
                StatusCode::FORBIDDEN,
                "Browser origins may not call webhooks",
            )
                .into_response();
        }
        return next.run(request).await;
    }

    // Non-browser clients (CLI, peer daemons) and same-origin GETs send no `Origin`. Let them
    // through without CORS headers; Host validation above blocks DNS rebinding and route auth
    // enforces credentials on every non-public endpoint.
    if headers.get(header::ORIGIN).is_none() {
        return next.run(request).await;
    }

    let Some(allowed_origin) = validated_origin_header(headers, &state.exposure) else {
        warn!(
            origin = ?headers.get(header::ORIGIN),
            path = %path_for_log(request.uri().path()),
            "rejected request with disallowed Origin header"
        );
        return (StatusCode::FORBIDDEN, "Disallowed Origin header").into_response();
    };

    if request.method() == Method::OPTIONS {
        return build_preflight_response(&request, allowed_origin);
    }

    let mut response = next.run(request).await;
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        attach_cors_headers(response.headers_mut(), allowed_origin);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::path_for_log;

    #[test]
    fn origin_rejection_log_path_redacts_preview_credentials() {
        assert_eq!(
            path_for_log("/api/preview-tunnel/example-token"),
            "/api/preview-tunnel/[redacted]",
        );
        assert_eq!(
            path_for_log("/api/preview-proxy/example-token/assets/script.js"),
            "/api/preview-proxy/[redacted]",
        );
        assert_eq!(path_for_log("/api/auth/clients"), "/api/auth/clients");
    }
}
