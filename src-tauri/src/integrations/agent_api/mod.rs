//! Local HTTP API that lets an AI agent (through an MCP server) drive the editor.
//!
//! Off by default. Enabled only when the app is started with `RAPIDRAW_AGENT_API=1`.
//! Listens on `127.0.0.1` only (port `RAPIDRAW_AGENT_API_PORT`, default 17356) and requires the
//! bearer token written at every start to `<app config dir>/agent-api.token` (mode 0600).
//! Exports are allowed only inside `RAPIDRAW_AGENT_EXPORT_ROOTS` (default `~/Pictures/RapidRAW Agent`);
//! the photos, folders and LUTs the agent names must be inside `RAPIDRAW_AGENT_LIBRARY_ROOTS`
//! (default `~/Pictures`, plus the export roots). Agent exports lose GPS and serial numbers unless
//! the app is started with `RAPIDRAW_AGENT_EXPORT_KEEP_GPS=1` (see `export_privacy`).
//! See `docs/agent-api.md`.

pub mod auth;
pub mod backend;
pub mod bridge;
pub mod export_privacy;
pub mod paths;
pub mod preview;
pub mod routes;
pub mod server;

#[cfg(test)]
mod http_tests;

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use tauri::{AppHandle, Manager};
use tokio::net::TcpListener;

pub const ENV_ENABLE: &str = "RAPIDRAW_AGENT_API";
pub const ENV_PORT: &str = "RAPIDRAW_AGENT_API_PORT";
pub const DEFAULT_PORT: u16 = 17356;
pub const TOKEN_FILE: &str = "agent-api.token";
pub const INFO_FILE: &str = "agent-api.json";

/// `1`, `true`, `yes` or `on` (case-insensitive) enable the API; anything else leaves it off.
pub fn enabled_from_env(value: Option<&str>) -> bool {
    value
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

pub fn port_from_env(value: Option<&str>) -> u16 {
    value
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(DEFAULT_PORT)
}

/// Starts the API in the background when enabled by the environment. Never blocks or panics.
pub fn start(app: &AppHandle) {
    if !enabled_from_env(std::env::var(ENV_ENABLE).ok().as_deref()) {
        return;
    }
    let port = port_from_env(std::env::var(ENV_PORT).ok().as_deref());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = run(app, port).await {
            log::error!("Agent API not started: {e}");
        }
    });
}

/// Deletes the token and info files of a previous run, so that clients never find the address of
/// a listener that is not this app (e.g. another process that took the port while it was closed).
pub fn remove_stale_files(config_dir: &Path) -> std::io::Result<()> {
    for name in [INFO_FILE, TOKEN_FILE] {
        match std::fs::remove_file(config_dir.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

async fn run(app: AppHandle, port: u16) -> Result<(), String> {
    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("no app config dir: {e}"))?;
    remove_stale_files(&config_dir)
        .map_err(|e| format!("cannot remove old files in {}: {e}", config_dir.display()))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;

    let token = auth::generate_token()?;
    let token_path = config_dir.join(TOKEN_FILE);
    auth::write_private_file(&token_path, &token)
        .map_err(|e| format!("cannot write {}: {e}", token_path.display()))?;

    let version = app.package_info().version.to_string();
    let export_roots = paths::export_roots_from_env(
        std::env::var(paths::ENV_EXPORT_ROOTS).ok().as_deref(),
        app.path().home_dir().ok().as_deref(),
    );
    let library_roots = paths::library_roots_from_env(
        std::env::var(paths::ENV_LIBRARY_ROOTS).ok().as_deref(),
        app.path().home_dir().ok().as_deref(),
        &export_roots,
    );
    let info = json!({
        "baseUrl": format!("http://127.0.0.1:{port}"),
        "port": port,
        "pid": std::process::id(),
        "tokenFile": token_path,
        "version": version,
        "apiVersion": server::API_VERSION,
        "exportRoots": export_roots,
        "libraryRoots": library_roots,
    });
    let info_path = config_dir.join(INFO_FILE);
    auth::write_private_file(&info_path, &info.to_string())
        .map_err(|e| format!("cannot write {}: {e}", info_path.display()))?;

    log::info!(
        "Agent API listening on http://127.0.0.1:{port} (token in {})",
        token_path.display()
    );

    let mut ctx = server::Ctx::new(
        token,
        port,
        version,
        bridge::TauriFrontend::new(app.clone()),
        Arc::new(backend::TauriBackend::new(app.clone())),
        export_roots,
        library_roots,
    );
    ctx.export_keep_gps =
        enabled_from_env(std::env::var(export_privacy::ENV_KEEP_GPS).ok().as_deref());
    let ctx = Arc::new(ctx);
    server::serve(listener, ctx).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_unless_explicitly_enabled() {
        assert!(!enabled_from_env(None));
        for off in ["", "0", "false", "no", "off", "2", "enable"] {
            assert!(!enabled_from_env(Some(off)), "{off:?}");
        }
        for on in ["1", "true", "TRUE", "yes", " on "] {
            assert!(enabled_from_env(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn stale_token_and_info_files_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(INFO_FILE), "{}").unwrap();
        std::fs::write(dir.path().join(TOKEN_FILE), "old").unwrap();
        std::fs::write(dir.path().join("settings.json"), "{}").unwrap();
        remove_stale_files(dir.path()).unwrap();
        assert!(!dir.path().join(INFO_FILE).exists());
        assert!(!dir.path().join(TOKEN_FILE).exists());
        assert!(
            dir.path().join("settings.json").exists(),
            "other files are kept"
        );
        // Nothing to remove is fine.
        remove_stale_files(dir.path()).unwrap();
    }

    #[test]
    fn port_defaults_when_missing_or_invalid() {
        assert_eq!(port_from_env(None), DEFAULT_PORT);
        assert_eq!(port_from_env(Some("0")), DEFAULT_PORT);
        assert_eq!(port_from_env(Some("abc")), DEFAULT_PORT);
        assert_eq!(port_from_env(Some("70000")), DEFAULT_PORT);
        assert_eq!(port_from_env(Some("18000")), 18000);
    }
}
