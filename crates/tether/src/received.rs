//! Shared files, links and text are handled in the daemon, even with the window closed.
use tether_core::{plugins::Update, Event, Service};
pub fn open(path: &str) -> anyhow::Result<()> {
    Ok(crate::exec::spawn_detached(
        std::process::Command::new("xdg-open").arg(path),
    )?)
}
static HISTORY: std::sync::Mutex<Vec<serde_json::Value>> = std::sync::Mutex::new(Vec::new());
pub fn history() -> Vec<serde_json::Value> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
fn remember(path: &str) {
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    history.insert(0,serde_json::json!({"path":path,"name":std::path::Path::new(path).file_name().unwrap_or_default().to_string_lossy()}));
    history.truncate(100);
}
pub async fn run(s: Service) {
    let mut events = s.subscribe();
    // Keep the clipboard owner alive: dropping it immediately loses the text on X11.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut clip = arboard::Clipboard::new().ok();
        while let Ok(text) = rx.recv() {
            if clip.is_none() {
                clip = arboard::Clipboard::new().ok();
            }
            if let Some(c) = &mut clip {
                let _ = c.set_text(text);
            }
        }
    });
    loop {
        match events.recv().await {
            Ok(Event::Update {
                update:
                    Update::FileReceived {
                        path,
                        open: should_open,
                    },
                ..
            }) => {
                remember(&path);
                if should_open {
                    let _ = open(&path);
                }
                tokio::spawn(async move {
                    let name = std::path::Path::new(&path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let mut desk = notify_rust::Notification::new();
                    desk.appname("Tether")
                        .summary(&format!("Received {name}"))
                        .action("open", "Open")
                        .action("folder", "Show in folder");
                    let clicked = crate::notify::show_and_wait(
                        desk,
                        std::future::pending(),
                        crate::notify::Until::Leave,
                        |_| {},
                    )
                    .await;
                    match clicked.as_deref() {
                        Some("open") => {
                            let _ = open(&path);
                        }
                        Some("folder") => {
                            if let Some(parent) = std::path::Path::new(&path).parent() {
                                let _ = open(&parent.to_string_lossy());
                            }
                        }
                        _ => {}
                    }
                });
            }
            // The window that asked shows the picture; it still belongs in the received list.
            Ok(Event::Update {
                update: Update::PhotoTaken { path },
                ..
            }) => remember(&path),
            Ok(Event::Update {
                update: Update::SharedText { text },
                ..
            }) => {
                let _ = tx.send(text);
                tokio::task::spawn_blocking(|| {
                    let _ = notify_rust::Notification::new()
                        .appname("Tether")
                        .summary("Text copied from your phone")
                        .show();
                });
            }
            Ok(Event::Update {
                update: Update::SharedUrl { url },
                ..
            }) => {
                // Only web links: xdg-open also accepts executable handlers and local paths.
                if url::Url::parse(&url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
                    let _ = open(&url);
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            _ => {}
        }
    }
}
