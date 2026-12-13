//! The service's local API, the same one the WebKit window uses: JSON lines over
//! $XDG_RUNTIME_DIR/tether/tether.sock. Requests carry ids; events arrive unasked.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
};

use anyhow::{Context, Result};
use serde_json::{Value, json};

pub fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("tether").join("tether.sock")
}

pub struct Client {
    out: UnixStream,
    next_id: u64,
}

impl Client {
    /// Connects and starts a reader thread that hands every line to `incoming`.
    pub fn connect(incoming: async_channel::Sender<Value>) -> Result<Self> {
        let path = socket_path();
        let stream = UnixStream::connect(&path)
            .with_context(|| format!("The service isn't running ({})", path.display()))?;
        let reader = BufReader::new(stream.try_clone()?);
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                // A line we can't read is skipped rather than ending the connection.
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if incoming.send_blocking(v).is_err() {
                        break;
                    }
                }
            }
            let _ = incoming.send_blocking(json!({"event": "disconnected"}));
        });
        Ok(Self {
            out: stream,
            next_id: 1,
        })
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))?;
        line.push(b'\n');
        self.out.write_all(&line)?;
        Ok(id)
    }
}
