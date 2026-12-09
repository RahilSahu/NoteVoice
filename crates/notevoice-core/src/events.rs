//! Event bus used for SSE progress streaming (generation queue, transcription).

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub kind: String,
    pub id: String,
    pub status: String,
    pub detail: String,
    pub at: String,
}

impl Event {
    pub fn new(kind: &str, id: &str, status: &str, detail: &str) -> Self {
        Self {
            kind: kind.to_string(),
            id: id.to_string(),
            status: status.to_string(),
            detail: detail.to_string(),
            at: crate::models::now(),
        }
    }
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    pub fn publish(&self, event: Event) {
        // A closed bus simply means nobody is listening, which is fine.
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}
