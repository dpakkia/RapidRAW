//! Bridge from the HTTP server to the React frontend.
//!
//! The editor state (adjustments, history, open image) lives in the frontend store, so changes that
//! must show up live in the window are sent as a Tauri event (`agent-api:request`) to the main
//! window. The `useAgentApiBridge` hook performs them with the store and answers with
//! `agent-api:response`, correlated by `id`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener};
use tokio::sync::oneshot;

pub const REQUEST_EVENT: &str = "agent-api:request";
pub const RESPONSE_EVENT: &str = "agent-api:response";
const MAIN_WINDOW: &str = "main";

#[derive(Debug, Clone, PartialEq)]
pub enum BridgeError {
    /// The window did not answer in time (closed, frozen, or the hook is not mounted).
    Timeout,
    /// The event could not be delivered.
    Unavailable(String),
    /// The frontend answered with an error.
    Frontend { code: String, message: String },
}

/// Something that can run an action in the frontend. A trait so the HTTP layer can be tested
/// without a Tauri window.
pub trait Frontend: Send + Sync + 'static {
    fn request(
        &self,
        action: &str,
        args: Value,
        timeout: Duration,
    ) -> BoxFuture<'static, Result<Value, BridgeError>>;
}

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;

/// Removes a request from `pending` when its future ends or is dropped (the HTTP client went away
/// before the answer), so abandoned requests do not pile up while the window does not answer.
struct PendingGuard {
    pending: Pending,
    id: String,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&self.id);
        }
    }
}

pub struct TauriFrontend {
    app: AppHandle,
    pending: Pending,
}

impl TauriFrontend {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let listener_pending = pending.clone();
        app.listen_any(RESPONSE_EVENT, move |event| {
            let Ok(payload) = serde_json::from_str::<Value>(event.payload()) else {
                log::warn!("agent API: unreadable response event");
                return;
            };
            let Some(id) = payload.get("id").and_then(Value::as_str) else {
                return;
            };
            let sender = listener_pending.lock().unwrap().remove(id);
            if let Some(sender) = sender {
                let _ = sender.send(payload);
            }
        });
        Arc::new(Self { app, pending })
    }
}

impl Frontend for TauriFrontend {
    fn request(
        &self,
        action: &str,
        args: Value,
        timeout: Duration,
    ) -> BoxFuture<'static, Result<Value, BridgeError>> {
        let id = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), sender);

        // The window drops requests that reach it after this instant (e.g. it was frozen and the
        // HTTP call already answered 504), so a timed-out edit is never applied late.
        let deadline_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| (d + timeout).as_millis() as u64)
            .unwrap_or(0);
        let payload = json!({ "id": id, "action": action, "args": args, "deadline": deadline_ms });
        let emitted = self.app.emit_to(MAIN_WINDOW, REQUEST_EVENT, payload);
        // Moved into the future: dropped with it even if it is never polled.
        let guard = PendingGuard {
            pending: self.pending.clone(),
            id,
        };

        Box::pin(async move {
            let _guard = guard;
            if let Err(e) = emitted {
                return Err(BridgeError::Unavailable(e.to_string()));
            }
            match tokio::time::timeout(timeout, receiver).await {
                Ok(Ok(response)) => parse_response(response),
                Ok(Err(_)) => Err(BridgeError::Unavailable("response channel closed".into())),
                Err(_) => Err(BridgeError::Timeout),
            }
        })
    }
}

/// `{ id, ok: true, data }` → `Ok(data)`; `{ id, ok: false, error: { code, message } }` → `Err`.
pub fn parse_response(response: Value) -> Result<Value, BridgeError> {
    if response.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(response.get("data").cloned().unwrap_or(Value::Null));
    }
    let error = response.get("error");
    let field = |name: &str, default: &str| {
        error
            .and_then(|e| e.get(name))
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };
    Err(BridgeError::Frontend {
        code: field("code", "frontend_error"),
        message: field("message", "The frontend reported an error."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abandoned_requests_leave_the_pending_map() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (sender, _receiver) = oneshot::channel();
        pending.lock().unwrap().insert("a".into(), sender);
        let guard = PendingGuard {
            pending: pending.clone(),
            id: "a".into(),
        };
        // A future that owns the guard and is dropped without ever being polled.
        let future = Box::pin(async move {
            let _guard = guard;
        });
        drop(future);
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn parses_success() {
        let r = parse_response(json!({"id": "1", "ok": true, "data": {"a": 1}}));
        assert_eq!(r, Ok(json!({"a": 1})));
    }

    #[test]
    fn parses_error_with_defaults() {
        let r = parse_response(json!({"id": "1", "ok": false, "error": {"code": "no_image"}}));
        assert_eq!(
            r,
            Err(BridgeError::Frontend {
                code: "no_image".into(),
                message: "The frontend reported an error.".into()
            })
        );
        let r = parse_response(json!({"id": "1"}));
        assert!(matches!(r, Err(BridgeError::Frontend { code, .. }) if code == "frontend_error"));
    }
}
