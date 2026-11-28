use url::Url;

/// Checks whether top-level WebView navigation to `url` is allowed.
///
/// Only KingsCode's bundled Tauri app origins are permitted in release builds.
/// In debug builds, the Vite dev server on `http://127.0.0.1:5733` is also allowed.
pub fn is_allowed_navigation_url(url: &Url, is_debug: bool) -> bool {
    let scheme = url.scheme();
    let host = url.host_str();

    let is_tauri_origin = matches!(
        (scheme, host),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    );
    if is_tauri_origin {
        return true;
    }

    if is_debug {
        let is_vite_dev = scheme == "http" && host == Some("127.0.0.1") && url.port() == Some(5733);
        if is_vite_dev {
            return true;
        }
    }

    false
}

/// Validates an external URL before opening it in the OS browser.
///
/// Strictly permits `http:` and `https:` URLs with a non-empty host so `file://`,
/// `javascript:`, `data:`, and custom schemes cannot be triggered from WebView content.
pub fn validate_external_http_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("External URL cannot be empty".to_string());
    }

    let parsed = match Url::parse(trimmed) {
        Ok(url) => url,
        Err(err) => return Err(format!("Invalid external URL: {err}")),
    };

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Disallowed URL scheme '{other}'; only http and https are permitted"
            ));
        }
    }

    if !parsed.has_host() {
        return Err("External URL must include a host".to_string());
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::{is_allowed_navigation_url, validate_external_http_url};
    use url::Url;

    fn parse_test_url(raw: &str) -> Url {
        match Url::parse(raw) {
            Ok(url) => url,
            Err(err) => panic!("failed to parse test URL '{raw}': {err}"),
        }
    }

    #[test]
    fn allows_tauri_bundled_origins_in_release() {
        assert!(is_allowed_navigation_url(
            &parse_test_url("tauri://localhost/index.html"),
            false
        ));
        assert!(is_allowed_navigation_url(
            &parse_test_url("https://tauri.localhost/"),
            false
        ));
        assert!(is_allowed_navigation_url(
            &parse_test_url("http://tauri.localhost/index.html"),
            false
        ));
    }

    #[test]
    fn allows_vite_dev_origin_only_in_debug() {
        let dev_url = parse_test_url("http://127.0.0.1:5733/");
        assert!(is_allowed_navigation_url(&dev_url, true));
        assert!(!is_allowed_navigation_url(&dev_url, false));

        let wrong_port = parse_test_url("http://127.0.0.1:5734/");
        assert!(!is_allowed_navigation_url(&wrong_port, true));

        let localhost_name = parse_test_url("http://localhost:5733/");
        assert!(!is_allowed_navigation_url(&localhost_name, true));
    }

    #[test]
    fn denies_external_and_file_top_level_navigation() {
        assert!(!is_allowed_navigation_url(
            &parse_test_url("https://example.com"),
            true
        ));
        assert!(!is_allowed_navigation_url(
            &parse_test_url("file:///Applications/Calculator.app"),
            true
        ));
        assert!(!is_allowed_navigation_url(
            &parse_test_url("data:text/html,<script>alert(1)</script>"),
            true
        ));
    }

    #[test]
    fn validates_external_http_and_https_urls_only() {
        match validate_external_http_url("https://github.com/pingdotgg/t3code") {
            Ok(url) => assert_eq!(url.scheme(), "https"),
            Err(err) => panic!("expected https URL to be accepted: {err}"),
        }

        match validate_external_http_url("http://127.0.0.1:3000/preview") {
            Ok(url) => assert_eq!(url.scheme(), "http"),
            Err(err) => panic!("expected localhost http URL to be accepted: {err}"),
        }

        assert!(validate_external_http_url("file:///System/Applications/Terminal.app").is_err());
        assert!(validate_external_http_url("javascript:alert(1)").is_err());
        assert!(validate_external_http_url("mailto:test@example.com").is_err());
        assert!(validate_external_http_url("   ").is_err());
    }
}
