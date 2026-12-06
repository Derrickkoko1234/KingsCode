#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Started by an ACP agent as KingsCode's MCP stdio bridge: serve that and exit, before any
    // app setup (which logs and could print to stdout, the bridge's protocol channel).
    if let Some(code) = kingscode_daemon::mcp_stdio_bridge::run_if_requested() {
        std::process::exit(code);
    }
    kingscode_desktop_lib::run();
}
