//! Implementation of `kingscode pair`: mints a one-time pairing code against
//! the running daemon, resolves the preferred advertised URL, adds alternate routes to the link,
//! prints URL, code, expiry, and scopes, and renders a Unicode half-block terminal QR code.
//! With `--peer`, mints a peer-link code with an explicit grant and prints the ordered origins
//! that Link Environment should try (verified HTTPS first, then an explicit A-side loopback).

use std::io::IsTerminal;

use kingscode_daemon::auth_http::PeerAccess;
use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use serde_json::{Map, Value, json};
use url::{Host, Url};

use crate::args::{PairArgs, QrMode};
use crate::runtime_files::DaemonHttpClient;

// Keep in sync with packages/shared/src/remote.ts.
const MAX_PAIRING_ALTERNATES: usize = 8;

/// Builds `<base>/pair#token=<code>&route=<encoded-origin>...` from available advertised endpoints.
pub fn build_pairing_url(
    base_url: &str,
    code: &str,
    endpoints: &[Value],
) -> Result<String, String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err("Base URL cannot be empty.".to_string());
    }
    let mut url = match Url::parse(trimmed) {
        Ok(parsed) => parsed,
        Err(err) => return Err(format!("Invalid base URL '{base_url}': {err}")),
    };
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(format!(
            "Unsupported URL scheme '{}' in '{base_url}'; expected http or https.",
            url.scheme()
        ));
    }

    let current_path = url.path().trim_end_matches('/');
    let next_path = if current_path.is_empty() {
        "/pair".to_string()
    } else if current_path.ends_with("/pair") {
        current_path.to_string()
    } else {
        format!("{current_path}/pair")
    };
    url.set_path(&next_path);
    url.set_query(None);

    let mut fragment = url::form_urlencoded::Serializer::new(String::new());
    fragment.append_pair("token", code.trim());
    if url.username().is_empty()
        && url.password().is_none()
        && is_allowed_pairing_origin(&url, true)
    {
        let primary = url.origin().ascii_serialization();
        let mut alternates = Vec::new();
        for endpoint in endpoints {
            if endpoint.get("status").and_then(Value::as_str) != Some("available")
                || endpoint.get("reachability").and_then(Value::as_str) == Some("loopback")
            {
                continue;
            }
            let Some(route) = endpoint
                .get("httpBaseUrl")
                .and_then(Value::as_str)
                .and_then(parse_peer_origin)
            else {
                continue;
            };
            if !is_allowed_pairing_origin(&route, false) {
                continue;
            }
            let origin = route.origin().ascii_serialization();
            if origin != primary {
                push_unique_origin(&mut alternates, origin);
            }
            if alternates.len() == MAX_PAIRING_ALTERNATES {
                break;
            }
        }
        for origin in alternates {
            fragment.append_pair("route", &origin);
        }
    }
    let encoded_fragment = fragment.finish();
    url.set_fragment(Some(&encoded_fragment));

    Ok(url.into())
}

fn find_available_endpoint_url(
    endpoints: &[Value],
    reachability: &str,
    require_https: bool,
) -> Option<String> {
    for endpoint in endpoints {
        if endpoint.get("status").and_then(Value::as_str) != Some("available") {
            continue;
        }
        if endpoint.get("reachability").and_then(Value::as_str) != Some(reachability) {
            continue;
        }
        let Some(raw_url) = endpoint.get("httpBaseUrl").and_then(Value::as_str) else {
            continue;
        };
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            continue;
        }
        if require_https
            && !trimmed
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
        {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// Selects the best available base URL from `GET /api/exposure/endpoints`:
/// Tailscale HTTPS (`private-network` over `https://`) first, then `public`, then first `lan`,
/// then `loopback`, finally falling back to `fallback_http_url`.
pub fn select_preferred_base_url(endpoints: &[Value], fallback_http_url: &str) -> String {
    if let Some(url) = find_available_endpoint_url(endpoints, "private-network", true) {
        return url;
    }
    if let Some(url) = find_available_endpoint_url(endpoints, "public", false) {
        return url;
    }
    if let Some(url) = find_available_endpoint_url(endpoints, "lan", false) {
        return url;
    }
    if let Some(url) = find_available_endpoint_url(endpoints, "loopback", false) {
        return url;
    }
    fallback_http_url.to_string()
}

/// Parses an HTTP(S) origin, rejecting userinfo, a base path, a query, or a fragment.
fn parse_peer_origin(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    let (_, authority) = match raw.split_once("://") {
        Some(parts) => parts,
        None => return None,
    };
    let authority = authority.trim_end_matches('/');
    if authority.is_empty()
        || authority.contains(['@', '/', '\\', '?', '#'])
        || raw.chars().any(char::is_whitespace)
    {
        return None;
    }
    let parsed = match Url::parse(raw) {
        Ok(url) => url,
        Err(_) => return None,
    };
    let is_plain_origin = parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none();
    if !is_plain_origin || !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    Some(parsed)
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Mirrors the shared client's plain-HTTP hostname policy for pairing origins.
fn is_allowed_pairing_origin(url: &Url, allow_loopback: bool) -> bool {
    let allow_https = url.scheme() == "https";
    let host = match url.host() {
        Some(Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
            Some(ipv4) => Host::Ipv4(ipv4),
            None => Host::Ipv6(ip),
        },
        Some(host) => host,
        None => return false,
    };
    match host {
        Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.');
            if domain == "localhost" || domain.ends_with(".localhost") {
                return allow_loopback;
            }
            allow_https || domain.ends_with(".local")
        }
        Host::Ipv4(ip) => {
            if ip.is_loopback() {
                return allow_loopback;
            }
            let [first, second, ..] = ip.octets();
            allow_https
                || ip.is_private()
                || ip.is_link_local()
                || (first == 100 && (64..=127).contains(&second))
        }
        Host::Ipv6(ip) => {
            if ip.is_loopback() {
                return allow_loopback;
            }
            allow_https || ip.is_unique_local() || ip.is_unicast_link_local()
        }
    }
}

fn push_unique_origin(origins: &mut Vec<String>, origin: String) {
    if !origins.contains(&origin) {
        origins.push(origin);
    }
}

/// Builds the ordered origin candidates for a peer link: available Tailscale HTTPS first, then
/// other available public HTTPS, then the explicit A-side loopback origin. B's own loopback and
/// plaintext LAN endpoints are never advertised as remote candidates.
pub fn select_peer_origins(endpoints: &[Value], explicit_loopback: Option<&str>) -> Vec<String> {
    let mut origins: Vec<String> = Vec::new();
    for tailscale_pass in [true, false] {
        for endpoint in endpoints {
            if endpoint.get("status").and_then(Value::as_str) != Some("available") {
                continue;
            }
            let reachability = endpoint.get("reachability").and_then(Value::as_str);
            let is_tailscale = reachability == Some("private-network");
            let is_remote = is_tailscale || reachability == Some("public");
            if !is_remote || is_tailscale != tailscale_pass {
                continue;
            }
            let Some(raw_url) = endpoint.get("httpBaseUrl").and_then(Value::as_str) else {
                continue;
            };
            let Some(url) = parse_peer_origin(raw_url) else {
                continue;
            };
            if url.scheme() != "https" || is_loopback_host(&url) {
                continue;
            }
            push_unique_origin(&mut origins, url.origin().ascii_serialization());
        }
    }
    if let Some(raw_loopback) = explicit_loopback
        && let Some(url) = parse_peer_origin(raw_loopback)
        && is_loopback_host(&url)
    {
        push_unique_origin(&mut origins, url.origin().ascii_serialization());
    }
    origins
}

/// Renders `url` as a compact Unicode half-block QR code for terminal output.
pub fn render_terminal_qr(url: &str) -> Result<String, String> {
    let code = match QrCode::new(url.as_bytes()) {
        Ok(qr) => qr,
        Err(err) => return Err(format!("Failed to encode QR code: {err}")),
    };
    Ok(code.render::<Dense1x2>().quiet_zone(true).build())
}

fn should_show_qr(qr_mode: QrMode, is_tty: bool) -> bool {
    match qr_mode {
        QrMode::ForceOn => true,
        QrMode::ForceOff => false,
        QrMode::Auto => is_tty,
    }
}

/// Mints a peer-link code on B and prints it with the ordered origins for Link Environment.
async fn run_peer(args: PairArgs) -> i32 {
    if let Some(ref explicit_url) = args.url {
        match parse_peer_origin(explicit_url) {
            Some(url) if is_loopback_host(&url) => {}
            _ => {
                eprintln!(
                    "Error: With --peer, --url must be an http(s) loopback origin such as http://127.0.0.1:4773 (your SSH forward)."
                );
                return 2;
            }
        }
    }

    let client = match DaemonHttpClient::connect(&args.data_dir) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    let inventory = match client.get_json("/api/exposure/endpoints").await {
        Ok(payload) => payload,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };
    let origins = match inventory.get("endpoints").and_then(Value::as_array) {
        Some(list) => select_peer_origins(list, args.url.as_deref()),
        None => select_peer_origins(&[], args.url.as_deref()),
    };

    let access = match args.peer_access {
        Some(level) => level,
        None => PeerAccess::ReadOnly,
    };
    let workspace = if args.allow_local {
        "local-and-worktree"
    } else {
        "worktree-only"
    };
    let project_ids = if args.projects.is_empty() {
        Value::Null
    } else {
        json!(args.projects)
    };
    let mut request_body = Map::new();
    request_body.insert("purpose".to_string(), json!("peer-link"));
    request_body.insert("access".to_string(), json!(access.as_str()));
    request_body.insert(
        "peerGrant".to_string(),
        json!({
            "projectIds": project_ids,
            "workspace": workspace,
            "allowClientPairing": args.allow_client_pairing,
        }),
    );
    if let Some(ref label) = args.label {
        request_body.insert("label".to_string(), json!(label));
    }
    if let Some(ttl_ms) = args.ttl_ms {
        request_body.insert("ttlMs".to_string(), json!(ttl_ms));
    }

    let created = match client
        .post_json(
            "/api/auth/pairing-token",
            Some(&Value::Object(request_body)),
        )
        .await
    {
        Ok(payload) => payload,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };
    let code = match created.get("credential").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None => {
            eprintln!("Error: Daemon response missing `credential`.");
            return 1;
        }
    };
    let expires_at = match created.get("expiresAt").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None => String::new(),
    };

    if args.json {
        println!(
            "{}",
            json!({
                "code": code,
                "expiresAt": expires_at,
                "access": access.as_str(),
                "projectIds": project_ids,
                "workspace": workspace,
                "allowClientPairing": args.allow_client_pairing,
                "origins": origins,
            })
        );
        return 0;
    }

    let projects_label = if args.projects.is_empty() {
        "all registered".to_string()
    } else {
        args.projects.join(", ")
    };
    println!("Peer code:      {code}");
    println!("Access:         {}", access.as_str());
    println!("Projects:       {projects_label}");
    println!("Workspace:      {workspace}");
    println!(
        "Client pairing: {}",
        if args.allow_client_pairing {
            "allowed"
        } else {
            "not allowed"
        }
    );
    if !expires_at.is_empty() {
        println!("Expires:        {expires_at}");
    }
    if origins.is_empty() {
        println!("Enter B's HTTPS origin or the A-side loopback SSH forward in Link Environment.");
    } else {
        println!("Origins, in the order Link Environment should try them:");
        for origin in &origins {
            println!("  {origin}");
        }
    }
    0
}

/// Runs `kingscode pair`, returning the process exit code.
pub async fn run(args: PairArgs) -> i32 {
    if args.peer {
        return run_peer(args).await;
    }

    if let Some(ref explicit_url) = args.url
        && let Err(msg) = build_pairing_url(explicit_url, "TESTCODE", &[])
    {
        eprintln!("Error: {msg}");
        return 2;
    }

    let client = match DaemonHttpClient::connect(&args.data_dir) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    let scope_names: Vec<&'static str> = args.scopes.iter().map(|scope| scope.as_str()).collect();
    let mut request_body = Map::new();
    if let Some(ref label) = args.label {
        request_body.insert("label".to_string(), json!(label));
    }
    if let Some(ttl_ms) = args.ttl_ms {
        request_body.insert("ttlMs".to_string(), json!(ttl_ms));
    }
    request_body.insert("scopes".to_string(), json!(scope_names));

    let created = match client
        .post_json(
            "/api/auth/pairing-token",
            Some(&Value::Object(request_body)),
        )
        .await
    {
        Ok(payload) => payload,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    let code = match created.get("credential").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None => {
            eprintln!("Error: Daemon response missing `credential`.");
            return 1;
        }
    };
    let expires_at = match created.get("expiresAt").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None => String::new(),
    };

    let inventory = match client.get_json("/api/exposure/endpoints").await {
        Ok(payload) => payload,
        // An explicit URL can still pair if the daemon cannot provide an endpoint inventory.
        Err(_) if args.url.is_some() => Value::Null,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };
    let endpoints = match inventory.get("endpoints").and_then(Value::as_array) {
        Some(endpoints) => endpoints.as_slice(),
        None => &[],
    };
    let base_url = match args.url {
        Some(explicit) => explicit,
        None => select_preferred_base_url(endpoints, &client.info().http_url),
    };

    let pairing_url = match build_pairing_url(&base_url, &code, endpoints) {
        Ok(url) => url,
        Err(msg) => {
            eprintln!("Error: {msg}");
            return 1;
        }
    };

    if args.json {
        println!(
            "{}",
            json!({
                "code": code,
                "url": pairing_url,
                "expiresAt": expires_at,
                "scopes": scope_names,
            })
        );
        return 0;
    }

    println!("URL:     {pairing_url}");
    println!("Code:    {code}");
    if !expires_at.is_empty() {
        println!("Expires: {expires_at}");
    }
    println!("Scopes:  {}", scope_names.join(", "));

    if should_show_qr(args.qr_mode, std::io::stdout().is_terminal()) {
        match render_terminal_qr(&pairing_url) {
            Ok(qr) => {
                println!();
                println!("{qr}");
            }
            Err(err) => {
                eprintln!("Warning: {err}");
            }
        }
    }

    0
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::args::QrMode;

    use super::{
        build_pairing_url, render_terminal_qr, select_peer_origins, select_preferred_base_url,
        should_show_qr,
    };

    #[test]
    fn peer_origins_prefer_tailscale_then_public_https_then_explicit_loopback() {
        let endpoints = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com/"}),
            json!({"reachability":"private-network","status":"unavailable","httpBaseUrl":"https://down.ts.net"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"https://box.ts.net"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"http://plain.ts.net"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"https://box.ts.net"}),
        ];
        assert_eq!(
            select_peer_origins(&endpoints, Some("http://127.0.0.1:4773/")),
            vec![
                "https://box.ts.net".to_string(),
                "https://code.example.com".to_string(),
                "http://127.0.0.1:4773".to_string(),
            ]
        );

        assert_eq!(
            select_peer_origins(&endpoints, None),
            vec![
                "https://box.ts.net".to_string(),
                "https://code.example.com".to_string(),
            ]
        );

        let lan_and_loopback_only = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
        ];
        assert!(select_peer_origins(&lan_and_loopback_only, None).is_empty());
        assert_eq!(
            select_peer_origins(&lan_and_loopback_only, Some("http://localhost:4773")),
            vec!["http://localhost:4773".to_string()]
        );
    }

    #[test]
    fn peer_origins_reject_remote_loopback_and_non_origin_urls() {
        let endpoints = vec![
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://127.0.0.1:3773"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://user@code.example.com"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com/app"}),
        ];
        assert!(select_peer_origins(&endpoints, Some("https://code.example.com")).is_empty());
        assert!(select_peer_origins(&[], Some("http://192.168.1.10:4773")).is_empty());
    }

    #[test]
    fn builds_pairing_url_matching_remote_ts() {
        assert_eq!(
            build_pairing_url("http://127.0.0.1:3773", "Q8RZ3NWD5KTC", &[]),
            Ok("http://127.0.0.1:3773/pair#token=Q8RZ3NWD5KTC".to_string())
        );
        assert_eq!(
            build_pairing_url("https://box.tailnet.ts.net/", "ABCD1234EFGH", &[]),
            Ok("https://box.tailnet.ts.net/pair#token=ABCD1234EFGH".to_string())
        );
        assert_eq!(
            build_pairing_url("https://example.com/app", "XYZ999", &[]),
            Ok("https://example.com/app/pair#token=XYZ999".to_string())
        );
        assert_eq!(
            build_pairing_url("https://example.com/pair", "XYZ999", &[]),
            Ok("https://example.com/pair#token=XYZ999".to_string())
        );
        assert!(build_pairing_url("not-a-url", "ABC", &[]).is_err());
        assert!(build_pairing_url("ftp://example.com", "ABC", &[]).is_err());
    }

    #[test]
    fn adds_available_safe_alternates_to_the_preferred_pairing_url() {
        let endpoints = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"https://box.tailnet.ts.net"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"https://BOX.tailnet.ts.net:443/"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com/"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com:443"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"https://[::ffff:127.0.0.1]"}),
            json!({"reachability":"public","status":"unavailable","httpBaseUrl":"https://offline.example.com"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"http://public.example.com"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://100.128.0.1"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://user:secret@proxy.example.com"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://proxy.example.com?token=CODE%2B123"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://proxy.example.com#token=CODE%2B123"}),
        ];
        let primary = select_preferred_base_url(&endpoints, "http://127.0.0.1:3773");
        assert_eq!(
            build_pairing_url(&primary, "CODE+123", &endpoints),
            Ok("https://box.tailnet.ts.net/pair#token=CODE%2B123&route=http%3A%2F%2F192.168.1.10%3A3773&route=https%3A%2F%2Fcode.example.com".to_string())
        );
    }

    #[test]
    fn keeps_explicit_origin_and_caps_unique_alternates() {
        let mut endpoints = vec![
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"http://100.64.0.1"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://[fe80::1]"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://machine.local"}),
        ];
        for index in 0..8 {
            endpoints.push(json!({"reachability":"public","status":"available","httpBaseUrl":format!("https://route{index}.example.com")}));
        }
        let link = match build_pairing_url("https://manual.example.com", "code", &endpoints) {
            Ok(link) => link,
            Err(error) => panic!("{error}"),
        };
        assert!(link.starts_with("https://manual.example.com/pair#token=code"));
        assert_eq!(link.matches("&route=").count(), 8);
        assert!(link.contains("&route=http%3A%2F%2F100.64.0.1"));
        assert!(link.contains("&route=http%3A%2F%2F%5Bfe80%3A%3A1%5D"));
        assert!(link.contains("&route=http%3A%2F%2Fmachine.local"));
        assert!(link.ends_with("&route=https%3A%2F%2Froute4.example.com"));
    }

    #[test]
    fn selects_tailscale_https_first_then_public_then_lan_then_loopback() {
        let all_endpoints = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"https://box.ts.net"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com"}),
        ];
        assert_eq!(
            select_preferred_base_url(&all_endpoints, "http://127.0.0.1:3773"),
            "https://box.ts.net"
        );

        let public_and_lan = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
            json!({"reachability":"public","status":"available","httpBaseUrl":"https://code.example.com"}),
        ];
        assert_eq!(
            select_preferred_base_url(&public_and_lan, "http://127.0.0.1:3773"),
            "https://code.example.com"
        );

        let unavailable_tailscale = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.10:3773"}),
            json!({"reachability":"lan","status":"available","httpBaseUrl":"http://192.168.1.11:3773"}),
            json!({"reachability":"private-network","status":"unavailable","httpBaseUrl":"https://box.ts.net"}),
        ];
        assert_eq!(
            select_preferred_base_url(&unavailable_tailscale, "http://127.0.0.1:3773"),
            "http://192.168.1.10:3773"
        );

        let loopback_only = vec![
            json!({"reachability":"loopback","status":"available","httpBaseUrl":"http://127.0.0.1:3773"}),
            json!({"reachability":"private-network","status":"available","httpBaseUrl":"http://not-https.ts.net"}),
        ];
        assert_eq!(
            select_preferred_base_url(&loopback_only, "http://127.0.0.1:9999"),
            "http://127.0.0.1:3773"
        );

        assert_eq!(
            select_preferred_base_url(&[], "http://127.0.0.1:9999"),
            "http://127.0.0.1:9999"
        );
    }

    #[test]
    fn renders_terminal_qr_code_and_respects_qr_mode() {
        let qr = match render_terminal_qr("https://box.ts.net/pair#token=ABCD1234EFGH") {
            Ok(text) => text,
            Err(err) => panic!("render_terminal_qr failed: {err}"),
        };
        assert!(qr.contains('\n'));
        assert!(qr.contains('█') || qr.contains('▀') || qr.contains('▄'));

        assert!(should_show_qr(QrMode::Auto, true));
        assert!(!should_show_qr(QrMode::Auto, false));
        assert!(should_show_qr(QrMode::ForceOn, false));
        assert!(!should_show_qr(QrMode::ForceOff, true));
    }
}
