//! An approval, file transfer or phone reply may outlive the permission that started it.
//! Each call has its own cancellation signal, so switching back on never revives an old request.

use super::{activity::record, refused, Config, Outcome, Perm, Tool};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    future::{poll_fn, Future},
    pin::{pin, Pin},
    sync::{LazyLock, RwLock},
    task::Poll,
};
use tokio::sync::oneshot;

#[derive(Default)]
struct Calls {
    stopping: bool,
    next: u64,
    running: HashMap<u64, (Perm, oneshot::Sender<()>)>,
}

static CALLS: LazyLock<RwLock<Calls>> = LazyLock::new(Default::default);

pub(super) fn count() -> usize {
    CALLS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .running
        .len()
}

/// Serialize the settings commit with dispatch, including the first poll after an approval.
/// Removing a sender wakes the waiting call even if the phone or desktop never answers.
pub(crate) fn save_permissions(changes: &Value, save: impl FnOnce() -> Result<()>) -> Result<()> {
    if !changes.as_object().is_some_and(|keys| {
        keys.keys()
            .any(|k| k.starts_with("agents_") || k == "features" || k == "screen_companion")
    }) {
        return save();
    }
    let mut calls = CALLS.write().unwrap_or_else(|e| e.into_inner());
    save()?;
    if changes.get("features").is_some()
        || changes["agents_yggdrasil"] == false
        || changes["agents_codes_confirm"] == true
    {
        crate::yggdrasil::cancel();
    }
    let cfg = Config::load().ok();
    calls.running.retain(|_, (perm, _)| {
        cfg.as_ref()
            .is_some_and(|c| c.agents_enabled && perm.allowed(c))
            && changes.get("features").is_none()
            && !matches!(perm, Perm::Apps | Perm::Screen | Perm::Input if changes.get("screen_companion").is_some())
            && !matches!(perm, Perm::Send if changes["agents_confirm_send"] == true)
            && !matches!(perm, Perm::Codes if changes["agents_codes_confirm"] == true)
    });
    Ok(())
}

pub(crate) fn shutdown() {
    let mut calls = CALLS.write().unwrap_or_else(|e| e.into_inner());
    calls.stopping = true;
    calls.running.clear();
}

pub(super) struct Pending<'a> {
    id: u64,
    tool: &'a Tool,
    client: &'a str,
    cancelled: oneshot::Receiver<()>,
    finished: bool,
}

impl<'a> Pending<'a> {
    pub(super) fn start(tool: &'a Tool, client: &'a str) -> Result<(Self, Config)> {
        let mut calls = CALLS.write().unwrap_or_else(|e| e.into_inner());
        if calls.stopping {
            bail!("Tether is stopping. No new agent requests can start.");
        }
        let cfg = Config::load()?;
        if let Some((note, why)) = refused(tool, &cfg) {
            drop(calls);
            record(tool, client, Outcome::Denied, Some(note));
            bail!(why);
        }
        calls.next += 1;
        let id = calls.next;
        let (tx, cancelled) = oneshot::channel();
        calls.running.insert(id, (tool.perm, tx));
        drop(calls);
        crate::api::ui_event(json!({"event": "agent_activity"}));
        Ok((
            Self {
                id,
                tool,
                client,
                cancelled,
                finished: false,
            },
            cfg,
        ))
    }

    pub(super) async fn run(
        mut self,
        work: impl Future<Output = Result<Value>>,
    ) -> Result<Result<Value>> {
        let mut work = pin!(work);
        // A select alone could race with a settings save between checking cancellation and
        // sending a text. Hold the read lock for one synchronous poll only, never over a wait.
        let result = poll_fn(|cx| {
            let calls = CALLS.read().unwrap_or_else(|e| e.into_inner());
            if Pin::new(&mut self.cancelled).poll(cx).is_ready() {
                return Poll::Ready(Err(if calls.stopping {
                    "Tether is stopping"
                } else {
                    "Agent permissions changed"
                }));
            }
            work.as_mut().poll(cx).map(Ok)
        })
        .await;
        self.finished = true;
        match result {
            Ok(v) => Ok(v),
            Err(reason) => {
                record(
                    self.tool,
                    self.client,
                    Outcome::Cancelled,
                    Some(reason.into()),
                );
                bail!("{reason}. Tether cancelled this request. Actions already sent to the phone may still finish.");
            }
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        CALLS
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .running
            .remove(&self.id);
        if !self.finished {
            record(
                self.tool,
                self.client,
                Outcome::Cancelled,
                Some("Agent cancelled or disconnected".into()),
            );
        }
    }
}
