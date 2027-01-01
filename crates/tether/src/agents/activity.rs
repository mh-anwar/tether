//! Settings > Agents > Recent activity: which agent used which tool, and what Tether decided.

use std::sync::Mutex;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tether_core::packet::now_millis;
use tracing::{debug, info};

use super::Tool;
use crate::config::Config;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Allowed,
    Denied,
    Cancelled,
    /// Allowed, but it didn't work (phone away, bad arguments).
    Failed,
}

/// One line of Settings > Agents > Recent activity. Never what was read or sent: only when, who,
/// which tool and what Tether decided.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub(super) struct Entry {
    at: i64,
    client: String,
    tool: String,
    title: String,
    outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

const KEEP: usize = 30;
static ACTIVITY: Mutex<Option<Vec<Entry>>> = Mutex::new(None);

pub(super) fn recent() -> Vec<Entry> {
    with_activity(|l| l.clone())
}

fn activity_path() -> Option<std::path::PathBuf> {
    Config::load()
        .ok()
        .map(|c| c.data_dir.join("agent-activity.json"))
}

fn with_activity<T>(f: impl FnOnce(&mut Vec<Entry>) -> T) -> T {
    let mut guard = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_or_insert_with(|| {
        activity_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    });
    f(list)
}

pub(super) fn record(tool: &Tool, client: &str, outcome: Outcome, note: Option<String>) {
    info!("agent \"{client}\": {} {outcome:?}", tool.name);
    let entry = Entry {
        at: now_millis(),
        client: client.into(),
        tool: tool.name.into(),
        title: tool.title.into(),
        outcome,
        note,
    };
    with_activity(|list| {
        list.insert(0, entry);
        list.truncate(KEEP);
        // Written before the list is let go: two calls ending together could otherwise save in the
        // wrong order, through the same temporary file.
        let saved = activity_path()
            .context("no data folder")
            .and_then(|path| crate::config::write_atomic(&path, &serde_json::to_vec(list)?));
        if let Err(e) = saved {
            debug!("saving agent activity: {e:#}");
        }
    });
    crate::api::ui_event(json!({"event": "agent_activity"}));
}
