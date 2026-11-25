//! Engine events to webview events.
//!
//! Task A forwards the engine event stream; task B forwards connection changes.
//! `emit` failures are logged at debug level and otherwise ignored.

use std::sync::Arc;

use ncc_types::{ConnectionState, EngineEvent};
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

use crate::client::EngineClient;

pub const EVENT_STATE: &str = "engine://state";
pub const EVENT_NOTICE: &str = "engine://notice";
pub const EVENT_CONNECTION: &str = "engine://connection";

pub struct EventBridge;

impl EventBridge {
    pub fn spawn(app: AppHandle, client: Arc<dyn EngineClient>) {
        spawn_events(app.clone(), client.clone());
        spawn_connection(app, client);
    }
}

fn spawn_events(app: AppHandle, client: Arc<dyn EngineClient>) {
    tauri::async_runtime::spawn(async move {
        let mut events = client.subscribe();
        loop {
            match events.recv().await {
                Ok(EngineEvent::State { snapshot }) => emit(&app, EVENT_STATE, &snapshot),
                Ok(EngineEvent::Notice { notice }) => emit(&app, EVENT_NOTICE, &notice),
                // Never buffer unbounded: on lag, resync from a fresh snapshot.
                Err(RecvError::Lagged(_)) => {
                    if let Ok(snapshot) = client.get_snapshot().await {
                        emit(&app, EVENT_STATE, &snapshot);
                    }
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

fn spawn_connection(app: AppHandle, client: Arc<dyn EngineClient>) {
    tauri::async_runtime::spawn(async move {
        let mut connection = client.connection();
        let state: ConnectionState = connection.borrow_and_update().clone();
        emit(&app, EVENT_CONNECTION, &state);
        while connection.changed().await.is_ok() {
            let state: ConnectionState = connection.borrow_and_update().clone();
            emit(&app, EVENT_CONNECTION, &state);
        }
    });
}

fn emit<T: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: &T) {
    if let Err(err) = app.emit(event, payload) {
        tracing::debug!(error = %err, event, "failed to emit webview event");
    }
}
