//! Session bus connections for calls to desktop services.

use std::time::Duration;

/// zbus waits forever for a reply by default, and the bus doesn't time calls out either: one
/// desktop service that hangs (a stuck notification server, a screensaver mid-restart) would stop
/// whatever awaited it until Tether restarts.
const METHOD_TIMEOUT: Duration = Duration::from_secs(5);

/// A new session bus connection whose method calls give up after `METHOD_TIMEOUT`.
pub async fn session() -> zbus::Result<zbus::Connection> {
    zbus::conn::Builder::session()
        .method_timeout(METHOD_TIMEOUT)
        .build()
        .await
}
