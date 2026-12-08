//! URL normalization and security policy for the daemon-hosted preview browser.
//!
//! Mirrors `@t3tools/shared/preview`: bare hosts default to `http://` for loopback
//! (`localhost`, `*.localhost`, `127.0.0.1`, `[::1]`) and `https://` otherwise, and only
//! `http:`, `https:`, and `about:blank` are permitted.

use url::Url;

/// Maximum permitted length of a preview URL in bytes/chars.
pub const PREVIEW_URL_MAX_LENGTH: usize = 2_048;

/// Reason a preview URL was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlPolicyError {
    Empty,
    TooLong { length: usize },
    Parse { detail: String },
    UnsupportedProtocol { protocol: String },
}

impl std::fmt::Display for UrlPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(
                f,
                "Invalid preview URL (empty). Use an http(s) URL or a schemeless host such as localhost:5173."
            ),
            Self::TooLong { length } => write!(
                f,
                "Invalid preview URL (length {length} exceeds maximum {PREVIEW_URL_MAX_LENGTH})."
            ),
            Self::Parse { detail } => write!(
                f,
                "Invalid preview URL ({detail}). Use an http(s) URL or a schemeless host such as localhost:5173."
            ),
            Self::UnsupportedProtocol { protocol } => write!(
                f,
                "Invalid preview URL (unsupported protocol `{protocol}`). Only http:, https:, and about:blank are allowed."
            ),
        }
    }
}

impl std::error::Error for UrlPolicyError {}

fn is_loopback_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "127.0.0.1"
        || lower == "::1"
        || lower == "[::1]"
        || lower.starts_with("127.")
}

fn looks_like_scheme(raw: &str) -> Option<&str> {
    let Some(colon_pos) = raw.find(':') else {
        return None;
    };
    let Some(candidate) = raw.get(..colon_pos) else {
        return None;
    };
    if candidate.is_empty() {
        return None;
    }
    let mut chars = candidate.chars();
    let Some(first) = chars.next() else {
        return None;
    };
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '+' || ch == '-' || ch == '.') {
        return None;
    }
    // Distinguish `localhost:5173` (host:port) from `mailto:foo` or `javascript:alert(1)`:
    // if the character right after `:` is an ASCII digit and there is no `//`, treat as host:port.
    let Some(rest) = raw.get(colon_pos + 1..) else {
        return None;
    };
    if !rest.starts_with("//") {
        let port_end = match rest.find(['/', '?', '#']) {
            Some(pos) => pos,
            None => rest.len(),
        };
        let port_part = match rest.get(..port_end) {
            Some(part) => part,
            None => "",
        };
        if !port_part.is_empty() && port_part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some(candidate)
}

/// Normalizes and validates a user- or agent-supplied preview URL.
pub fn normalize_preview_url(raw: &str) -> Result<String, UrlPolicyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(UrlPolicyError::Empty);
    }
    if trimmed.len() > PREVIEW_URL_MAX_LENGTH {
        return Err(UrlPolicyError::TooLong {
            length: trimmed.len(),
        });
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_string());
    }

    let candidate = if let Some(scheme) = looks_like_scheme(trimmed) {
        let lower_scheme = scheme.to_ascii_lowercase();
        if lower_scheme != "http" && lower_scheme != "https" {
            return Err(UrlPolicyError::UnsupportedProtocol {
                protocol: format!("{lower_scheme}:"),
            });
        }
        trimmed.to_string()
    } else {
        // Bare host: extract host portion to choose http (loopback) vs https.
        let host_end = match trimmed.find(['/', '?', '#']) {
            Some(pos) => pos,
            None => trimmed.len(),
        };
        let authority = match trimmed.get(..host_end) {
            Some(part) => part,
            None => trimmed,
        };
        let host = if authority.starts_with('[') {
            match authority.find(']') {
                Some(end) => match authority.get(..=end) {
                    Some(part) => part,
                    None => authority,
                },
                None => authority,
            }
        } else {
            match authority.rfind(':') {
                Some(colon) => match authority.get(..colon) {
                    Some(part) => part,
                    None => authority,
                },
                None => authority,
            }
        };
        let scheme = if is_loopback_host(host) {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://{trimmed}")
    };

    let parsed = match Url::parse(&candidate) {
        Ok(url) => url,
        Err(err) => {
            return Err(UrlPolicyError::Parse {
                detail: err.to_string(),
            });
        }
    };

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(UrlPolicyError::UnsupportedProtocol {
                protocol: format!("{other}:"),
            });
        }
    }

    if parsed.host_str().is_none() {
        return Err(UrlPolicyError::Parse {
            detail: "missing host".to_string(),
        });
    }

    let normalized = parsed.to_string();
    if normalized.len() > PREVIEW_URL_MAX_LENGTH {
        return Err(UrlPolicyError::TooLong {
            length: normalized.len(),
        });
    }
    Ok(normalized)
}

/// Builds a validated loopback URL for an `environment-port` navigation target.
pub fn normalize_environment_port_url(
    port: u16,
    protocol: Option<&str>,
    path: Option<&str>,
) -> Result<String, UrlPolicyError> {
    if port == 0 {
        return Err(UrlPolicyError::Parse {
            detail: "port must be between 1 and 65535".to_string(),
        });
    }
    let scheme = match protocol {
        None | Some("http") => "http",
        Some("https") => "https",
        Some(other) => {
            return Err(UrlPolicyError::UnsupportedProtocol {
                protocol: format!("{other}:"),
            });
        }
    };
    let suffix = match path {
        None => String::new(),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                String::new()
            } else if trimmed.starts_with('/')
                || trimmed.starts_with('?')
                || trimmed.starts_with('#')
            {
                trimmed.to_string()
            } else {
                format!("/{trimmed}")
            }
        }
    };
    normalize_preview_url(&format!("{scheme}://127.0.0.1:{port}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::{UrlPolicyError, normalize_environment_port_url, normalize_preview_url};

    #[test]
    fn normalizes_loopback_and_public_hosts() {
        assert_eq!(
            normalize_preview_url("localhost:5173"),
            Ok("http://localhost:5173/".to_string())
        );
        assert_eq!(
            normalize_preview_url("127.0.0.1:3000/app?tab=1"),
            Ok("http://127.0.0.1:3000/app?tab=1".to_string())
        );
        assert_eq!(
            normalize_preview_url("example.com/docs"),
            Ok("https://example.com/docs".to_string())
        );
        assert_eq!(
            normalize_preview_url("about:blank"),
            Ok("about:blank".to_string())
        );
    }

    #[test]
    fn rejects_dangerous_protocols() {
        assert_eq!(
            normalize_preview_url("file:///etc/passwd"),
            Err(UrlPolicyError::UnsupportedProtocol {
                protocol: "file:".to_string()
            })
        );
        assert_eq!(
            normalize_preview_url("javascript:alert(1)"),
            Err(UrlPolicyError::UnsupportedProtocol {
                protocol: "javascript:".to_string()
            })
        );
        assert_eq!(
            normalize_preview_url("chrome://settings"),
            Err(UrlPolicyError::UnsupportedProtocol {
                protocol: "chrome:".to_string()
            })
        );
        assert_eq!(
            normalize_preview_url("data:text/html,<h1>hi</h1>"),
            Err(UrlPolicyError::UnsupportedProtocol {
                protocol: "data:".to_string()
            })
        );
    }

    #[test]
    fn builds_environment_port_target() {
        assert_eq!(
            normalize_environment_port_url(5173, None, Some("settings?tab=account")),
            Ok("http://127.0.0.1:5173/settings?tab=account".to_string())
        );
        assert_eq!(
            normalize_environment_port_url(8443, Some("https"), Some("/health")),
            Ok("https://127.0.0.1:8443/health".to_string())
        );
    }
}
