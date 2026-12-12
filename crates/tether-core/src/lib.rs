//! KDE Connect protocol (v8) implementation: discovery, TLS links, pairing and plugins.
//!
//! Upstream references are cited as `kdeconnect-kde:<path>` (desktop) and
//! `kdeconnect-android:<path>` (phone) so behaviour can be checked against the source.

pub mod cache;
pub mod cert;
pub mod discovery;
pub mod dns;
pub mod error;
pub mod identity;
pub mod link;
pub mod mdns;
pub mod netwatch;
pub mod otp;
pub mod packet;
pub mod payload;
pub mod plugins;
pub mod readiness;
pub mod screen;
pub mod service;
pub mod store;
pub mod tls;

pub use error::{Error, Result};
pub use identity::Identity;
pub use packet::Packet;
pub use service::{Config, DeviceSummary, Event, PairState, Service};

pub mod sim;
