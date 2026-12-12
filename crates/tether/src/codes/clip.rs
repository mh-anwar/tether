//! Copying a code: the background service puts it on the clipboard (so on X11 it survives the
//! window closing), marks it for clipboard managers to leave out of their history, keeps clipboard
//! sync from sending it to the phone, and clears it after 30 s if it is still there.

use std::{
    sync::{mpsc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use sha2::{Digest, Sha256};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// The copied code, hashed: clipboard sync compares against it without keeping the code.
static SECRET: Mutex<Option<[u8; 32]>> = Mutex::new(None);

fn hash(text: &str) -> [u8; 32] {
    Sha256::digest(text.trim().as_bytes()).into()
}

/// Whether `text` is a code we copied; clipboard sync doesn't send it.
pub fn is_secret(text: &str) -> bool {
    SECRET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|h| h == hash(text))
}

type Job = (String, mpsc::Sender<Result<(), String>>);

fn worker() -> &'static Mutex<mpsc::Sender<Job>> {
    static TX: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("code-clipboard".into())
            .spawn(move || run(rx))
            .ok();
        Mutex::new(tx)
    })
}

/// Puts `code` on the clipboard; blocks briefly (call off the async workers).
pub fn copy_secret(code: &str) -> Result<()> {
    let (done, wait) = mpsc::channel();
    worker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((code.to_string(), done))
        .map_err(|_| anyhow!("No clipboard on this desktop."))?;
    wait.recv_timeout(Duration::from_secs(5))
        .map_err(|_| anyhow!("The clipboard didn't answer."))?
        .map_err(|e| anyhow!(e))
}

fn run(rx: mpsc::Receiver<Job>) {
    // One clipboard for the thread's life: on X11 the text lives only as long as its owner.
    let mut clip: Option<arboard::Clipboard> = None;
    let mut clear_at: Option<Instant> = None;
    loop {
        let job = match clear_at {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(j) => Some(j),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(j) => Some(j),
                Err(_) => return,
            },
        };
        match job {
            Some((code, done)) => {
                if clip.is_none() {
                    clip = arboard::Clipboard::new().ok();
                }
                let r = match clip.as_mut() {
                    Some(c) => {
                        // Set before writing, so clipboard sync's next look already knows it.
                        *SECRET.lock().unwrap_or_else(|e| e.into_inner()) = Some(hash(&code));
                        set(c, &code)
                    }
                    None => Err("No clipboard on this desktop.".to_string()),
                };
                if r.is_err() {
                    clip = None;
                } else {
                    clear_at = Some(Instant::now() + CLEAR_AFTER);
                }
                let _ = done.send(r);
            }
            None => {
                clear_at = None;
                if let Some(c) = clip.as_mut() {
                    // Only our code: if the person copied something else since, it stays.
                    if c.get_text().is_ok_and(|t| is_secret(&t)) {
                        let _ = c.clear();
                    }
                }
                *SECRET.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn set(c: &mut arboard::Clipboard, code: &str) -> Result<(), String> {
    use arboard::SetExtLinux;
    // x-kde-passwordManagerHint: Klipper, GNOME's and other managers skip it.
    c.set()
        .exclude_from_history()
        .text(code.to_string())
        .map_err(|_| "Couldn't copy the code.".to_string())
}

#[cfg(not(target_os = "linux"))]
fn set(c: &mut arboard::Clipboard, code: &str) -> Result<(), String> {
    c.set_text(code.to_string())
        .map_err(|_| "Couldn't copy the code.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_recognised_by_hash() {
        *SECRET.lock().unwrap() = Some(hash("123456"));
        assert!(is_secret("123456"));
        assert!(is_secret("123456\n"));
        assert!(!is_secret("654321"));
        *SECRET.lock().unwrap() = None;
        assert!(!is_secret("123456"));
    }
}
