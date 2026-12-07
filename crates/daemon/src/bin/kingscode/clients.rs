//! Implementation of `kingscode clients` (`list` and `revoke`).

use std::fmt::Write as _;

use kingscode_daemon::auth_scope::{AuthScope, parse_scope_list};
use serde_json::{Value, json};

use crate::args::{
    ClientsCommand, ClientsListArgs, ClientsRevokeArgs, OPERATOR_SCOPES, READONLY_SCOPES,
    RevokeTarget,
};
use crate::runtime_files::DaemonHttpClient;

fn summarize_scopes(raw_permissions: &[&str]) -> String {
    if raw_permissions.is_empty() {
        return "-".to_string();
    }
    let parsed = parse_scope_list(raw_permissions.iter().copied());
    if parsed == AuthScope::ALL {
        return "owner".to_string();
    }
    if parsed == OPERATOR_SCOPES {
        return "operator".to_string();
    }
    if parsed == READONLY_SCOPES {
        return "readonly".to_string();
    }
    raw_permissions.join(",")
}

/// Renders active client sessions into an aligned table (`ID`, `LABEL`, `SCOPES`, `CREATED`,
/// `LAST SEEN`, `CONNECTED`).
pub fn format_clients_table(sessions: &[Value]) -> String {
    const HEADERS: [&str; 6] = ["ID", "LABEL", "SCOPES", "CREATED", "LAST SEEN", "CONNECTED"];
    let mut widths: [usize; 6] = HEADERS.map(str::len);

    let mut rows: Vec<[String; 6]> = Vec::with_capacity(sessions.len());
    for session in sessions {
        let session_id = match session.get("sessionId").and_then(Value::as_str) {
            Some(id) if !id.trim().is_empty() => id.to_string(),
            _ => "-".to_string(),
        };
        let label = match session
            .get("client")
            .and_then(|c| c.get("label"))
            .and_then(Value::as_str)
        {
            Some(label) if !label.trim().is_empty() => label.trim().to_string(),
            _ => "(unlabeled)".to_string(),
        };
        let permissions: Vec<&str> = match session.get("permissions").and_then(Value::as_array) {
            Some(list) => list.iter().filter_map(Value::as_str).collect(),
            None => Vec::new(),
        };
        let scopes = summarize_scopes(&permissions);
        let created = match session.get("issuedAt").and_then(Value::as_str) {
            Some(ts) if !ts.trim().is_empty() => ts.to_string(),
            _ => "-".to_string(),
        };
        let last_seen = match session.get("lastConnectedAt").and_then(Value::as_str) {
            Some(ts) if !ts.trim().is_empty() => ts.to_string(),
            _ => "never".to_string(),
        };
        let connected = match session.get("connected").and_then(Value::as_bool) {
            Some(true) => "yes".to_string(),
            _ => "no".to_string(),
        };

        let row = [session_id, label, scopes, created, last_seen, connected];
        for (width, cell) in widths.iter_mut().zip(row.iter()) {
            if cell.len() > *width {
                *width = cell.len();
            }
        }
        rows.push(row);
    }

    let mut out = String::new();
    write_table_row(&mut out, &HEADERS, &widths);
    for row in &rows {
        let [id, label, scopes, created, last_seen, connected] = row;
        let cells: [&str; 6] = [
            id.as_str(),
            label.as_str(),
            scopes.as_str(),
            created.as_str(),
            last_seen.as_str(),
            connected.as_str(),
        ];
        write_table_row(&mut out, &cells, &widths);
    }
    out
}

fn write_table_row(out: &mut String, cells: &[&str; 6], widths: &[usize; 6]) {
    let mut iter = cells.iter().zip(widths.iter()).peekable();
    while let Some((cell, width)) = iter.next() {
        if iter.peek().is_some() {
            let _ = write!(out, "{cell:<width$}  ");
        } else {
            let _ = writeln!(out, "{cell}");
        }
    }
}

/// Runs `kingscode clients`, returning the process exit code.
pub async fn run(command: ClientsCommand) -> i32 {
    match command {
        ClientsCommand::List(args) => run_list(args).await,
        ClientsCommand::Revoke(args) => run_revoke(args).await,
    }
}

async fn run_list(args: ClientsListArgs) -> i32 {
    let client = match DaemonHttpClient::connect(&args.data_dir) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    let payload = match client.get_json("/api/auth/clients").await {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    if args.json {
        match serde_json::to_string_pretty(&payload) {
            Ok(pretty) => println!("{pretty}"),
            Err(_) => println!("{payload}"),
        }
        return 0;
    }

    let sessions = match payload.get("clientSessions").and_then(Value::as_array) {
        Some(list) => list,
        None => {
            eprintln!("Error: Unexpected response format from /api/auth/clients.");
            return 1;
        }
    };

    if sessions.is_empty() {
        println!("No paired clients.");
        return 0;
    }

    print!("{}", format_clients_table(sessions));
    0
}

async fn run_revoke(args: ClientsRevokeArgs) -> i32 {
    let client = match DaemonHttpClient::connect(&args.data_dir) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("{}", err.message());
            return 1;
        }
    };

    match args.target {
        RevokeTarget::ClientId(session_id) => {
            let body = json!({ "sessionId": session_id });
            let payload = match client
                .post_json("/api/auth/clients/revoke", Some(&body))
                .await
            {
                Ok(value) => value,
                Err(err) => {
                    eprintln!("{}", err.message());
                    return 1;
                }
            };
            let revoked = matches!(payload.get("revoked").and_then(Value::as_bool), Some(true));
            if revoked {
                println!("Revoked client {session_id}.");
                0
            } else {
                eprintln!("Client {session_id} was not found or is already revoked.");
                1
            }
        }
        RevokeTarget::All => {
            // The CLI authenticates with the per-launch LaunchToken (Principal::Owner, where
            // client_id() is None), so /api/auth/clients/revoke-others atomically revokes every
            // active paired client session and kicks all of their live WebSockets.
            let body = json!({});
            let payload = match client
                .post_json("/api/auth/clients/revoke-others", Some(&body))
                .await
            {
                Ok(value) => value,
                Err(err) => {
                    eprintln!("{}", err.message());
                    return 1;
                }
            };
            let count = match payload.get("revokedCount").and_then(Value::as_u64) {
                Some(n) => n,
                None => 0,
            };
            println!("Revoked {count} client(s).");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use kingscode_daemon::auth_scope::AuthScope;
    use serde_json::json;

    use super::format_clients_table;

    #[test]
    fn formats_clients_table_with_expected_columns_and_scope_summaries() {
        let all_scopes: Vec<&str> = AuthScope::ALL.into_iter().map(AuthScope::as_str).collect();
        let sessions = vec![
            json!({
                "sessionId": "sess-1",
                "client": { "label": "iPhone" },
                "permissions": all_scopes,
                "issuedAt": "2026-12-07T10:00:00Z",
                "lastConnectedAt": "2026-12-07T11:30:00Z",
                "connected": true,
            }),
            json!({
                "sessionId": "sess-2",
                "client": {},
                "permissions": ["orchestration:read", "terminal:read"],
                "issuedAt": "2026-12-07T09:00:00Z",
                "lastConnectedAt": null,
                "connected": false,
            }),
        ];

        let table = format_clients_table(&sessions);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        let header = match lines.first() {
            Some(line) => *line,
            None => panic!("missing header"),
        };
        assert!(header.contains("ID"));
        assert!(header.contains("LABEL"));
        assert!(header.contains("SCOPES"));
        assert!(header.contains("CREATED"));
        assert!(header.contains("LAST SEEN"));
        assert!(header.contains("CONNECTED"));

        let first = match lines.get(1) {
            Some(line) => *line,
            None => panic!("missing first row"),
        };
        assert!(first.contains("sess-1"));
        assert!(first.contains("iPhone"));
        assert!(first.contains("owner"));
        assert!(first.contains("2026-12-07T10:00:00Z"));
        assert!(first.contains("2026-12-07T11:30:00Z"));
        assert!(first.contains("yes"));

        let second = match lines.get(2) {
            Some(line) => *line,
            None => panic!("missing second row"),
        };
        assert!(second.contains("sess-2"));
        assert!(second.contains("(unlabeled)"));
        assert!(second.contains("orchestration:read,terminal:read"));
        assert!(second.contains("never"));
        assert!(second.contains("no"));
    }
}
