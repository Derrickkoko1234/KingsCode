//! Implementation of `kingscode info`: inspects the running daemon over loopback
//! or falls back to reading `environment_meta` strictly read-only from SQLite when stopped.

use serde_json::{Value, json};

use crate::args::InfoArgs;
use crate::runtime_files::{DaemonHttpClient, read_persisted_environment_meta};

fn derive_exposure_mode(endpoints: &[Value]) -> &'static str {
    let has_public = endpoints.iter().any(|endpoint| {
        endpoint.get("reachability").and_then(Value::as_str) == Some("public")
            && endpoint.get("status").and_then(Value::as_str) == Some("available")
    });
    if has_public {
        return "remote-reachable";
    }
    let has_lan = endpoints.iter().any(|endpoint| {
        endpoint.get("reachability").and_then(Value::as_str) == Some("lan")
            && endpoint.get("status").and_then(Value::as_str) == Some("available")
    });
    if has_lan {
        return "lan";
    }
    "local-only"
}

fn has_tailscale_serve(endpoints: &[Value]) -> bool {
    endpoints.iter().any(|endpoint| {
        endpoint.get("reachability").and_then(Value::as_str) == Some("private-network")
            && endpoint.get("status").and_then(Value::as_str) == Some("available")
    })
}

/// Runs `kingscode info`, returning the process exit code.
pub async fn run(args: InfoArgs) -> i32 {
    let data_dir_str = args.data_dir.display().to_string();

    let mut running = false;
    let mut pid: Option<u32> = None;
    let mut environment_id: Option<String> = None;
    let mut label: Option<String> = None;
    let mut machine_kind: Option<String> = None;
    let mut version: String = env!("CARGO_PKG_VERSION").to_string();
    let mut port: Option<u16> = None;
    let mut configured_port: Option<u16> = None;
    let mut exposure_mode: Option<String> = None;
    let mut tailscale_serve_enabled = false;
    let mut advertised_endpoints: Vec<Value> = Vec::new();

    if let Ok(client) = DaemonHttpClient::connect(&args.data_dir)
        && let Ok(descriptor) = client.get_json("/.well-known/t3/environment").await
    {
        running = true;
        pid = Some(client.info().pid);
        port = Some(client.info().port);
        version = match descriptor.get("serverVersion").and_then(Value::as_str) {
            Some(v) if !v.trim().is_empty() => v.to_string(),
            _ => client.info().version.clone(),
        };
        environment_id = match descriptor.get("environmentId").and_then(Value::as_str) {
            Some(id) => Some(id.to_string()),
            None => Some(client.info().environment_id.clone()),
        };
        label = match descriptor.get("label").and_then(Value::as_str) {
            Some(name) if !name.trim().is_empty() => Some(name.to_string()),
            _ => Some(client.info().label.clone()),
        };
        machine_kind = descriptor
            .get("platform")
            .and_then(|platform| platform.get("machine"))
            .and_then(Value::as_str)
            .map(str::to_string);

        if let Ok(endpoints_payload) = client.get_json("/api/exposure/endpoints").await
            && let Some(list) = endpoints_payload.get("endpoints").and_then(Value::as_array)
        {
            advertised_endpoints = list.clone();
            exposure_mode = Some(derive_exposure_mode(&advertised_endpoints).to_string());
            tailscale_serve_enabled = has_tailscale_serve(&advertised_endpoints);
        }
    } else if let Some(persisted) = read_persisted_environment_meta(&args.data_dir).await {
        environment_id = Some(persisted.environment_id);
        label = Some(persisted.label);
        machine_kind = Some(persisted.machine_kind);
        exposure_mode = Some(persisted.exposure_mode);
        tailscale_serve_enabled = persisted.tailscale_serve_enabled;
        if persisted.bind_port > 0 {
            configured_port = Some(persisted.bind_port);
        }
    }

    if args.json {
        let payload = json!({
            "running": running,
            "pid": pid,
            "environmentId": environment_id,
            "label": label,
            "machineKind": machine_kind,
            "version": version,
            "port": port,
            "configuredPort": configured_port,
            "exposureMode": exposure_mode,
            "tailscaleServeEnabled": tailscale_serve_enabled,
            "advertisedEndpoints": advertised_endpoints,
            "dataDir": data_dir_str,
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(pretty) => println!("{pretty}"),
            Err(_) => println!("{payload}"),
        }
        return 0;
    }

    match pid {
        Some(active_pid) => println!("Running:         yes (pid {active_pid})"),
        None => println!("Running:         no"),
    }
    println!("Data directory:  {data_dir_str}");
    println!("Version:         {version}");
    println!(
        "Environment ID:  {}",
        match environment_id.as_deref() {
            Some(id) => id,
            None => "-",
        }
    );
    println!(
        "Label:           {}",
        match label.as_deref() {
            Some(name) => name,
            None => "-",
        }
    );
    println!(
        "Machine kind:    {}",
        match machine_kind.as_deref() {
            Some(kind) => kind,
            None => "-",
        }
    );
    println!(
        "Port:            {}",
        match (port, configured_port) {
            (Some(p), _) => p.to_string(),
            (None, Some(cfg_p)) => format!("{cfg_p} (configured, stopped)"),
            (None, None) => "-".to_string(),
        }
    );
    println!(
        "Exposure mode:   {}",
        match exposure_mode.as_deref() {
            Some(mode) => {
                if tailscale_serve_enabled {
                    format!("{mode} (+ tailscale serve)")
                } else {
                    mode.to_string()
                }
            }
            None => "-".to_string(),
        }
    );

    if advertised_endpoints.is_empty() {
        println!("Endpoints:       -");
    } else {
        println!("Endpoints:");
        for endpoint in &advertised_endpoints {
            let reachability = match endpoint.get("reachability").and_then(Value::as_str) {
                Some(r) => r,
                None => "unknown",
            };
            let status = match endpoint.get("status").and_then(Value::as_str) {
                Some(s) => s,
                None => "unknown",
            };
            let url = match endpoint.get("httpBaseUrl").and_then(Value::as_str) {
                Some(u) => u,
                None => "-",
            };
            println!("  - [{reachability}] {url} ({status})");
        }
    }

    0
}
