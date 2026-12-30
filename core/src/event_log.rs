use crate::error_catalog::{ErrorAction, ErrorKind};
use crate::state::ClonePhase;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Structured JSONL event emitted on stdout by `neorejoin-core`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreEvent {
    pub ts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pkg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<ClonePhase>,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    pub enum_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ErrorKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<ErrorAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_in_sec: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejoins: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_fails: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consecutive_fails: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_ram_pct: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_discord: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

impl CoreEvent {
    pub fn simple(ts: u64, event: &str, detail: impl Into<String>) -> Self {
        Self {
            ts,
            pkg: None,
            phase: None,
            event: event.to_string(),
            source: None,
            code: None,
            enum_name: None,
            kind: None,
            action: None,
            retry_in_sec: None,
            status: None,
            detail: Some(detail.into()),
            raw: None,
            rejoins: None,
            total_fails: None,
            consecutive_fails: None,
            next_retry_at_ms: None,
            cpu_percent: None,
            free_ram_pct: None,
            notify_discord: None,
            discord_text: None,
            screenshot: None,
            payload: None,
        }
    }

    pub fn clone_log(ts: u64, pkg: &str, phase: ClonePhase, detail: impl Into<String>) -> Self {
        Self {
            ts,
            pkg: Some(pkg.to_string()),
            phase: Some(phase),
            event: "log".to_string(),
            source: None,
            code: None,
            enum_name: None,
            kind: None,
            action: None,
            retry_in_sec: None,
            status: None,
            detail: Some(detail.into()),
            raw: None,
            rejoins: None,
            total_fails: None,
            consecutive_fails: None,
            next_retry_at_ms: None,
            cpu_percent: None,
            free_ram_pct: None,
            notify_discord: None,
            discord_text: None,
            screenshot: None,
            payload: None,
        }
    }

    pub fn to_jsonl(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Bounded FIFO ring buffer of recent structured events.
#[derive(Debug)]
pub struct EventRing {
    cap: usize,
    buf: VecDeque<CoreEvent>,
}

impl EventRing {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            buf: VecDeque::with_capacity(cap.min(256)),
        }
    }

    pub fn push(&mut self, ev: CoreEvent) {
        if self.buf.len() >= self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(ev);
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &CoreEvent> {
        self.buf.iter()
    }
}
