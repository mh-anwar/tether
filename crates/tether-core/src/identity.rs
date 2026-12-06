//! Identity packets and device ids.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{packet::Packet, Error, Result};

pub const PROTOCOL_VERSION: i64 = 8;
pub const IDENTITY: &str = "kdeconnect.identity";
pub const UDP_PORT: u16 = 1716;
/// kdeconnect-kde:core/backends/lan/lanlinkprovider.h
pub const MIN_TCP_PORT: u16 = 1716;
pub const MAX_TCP_PORT: u16 = 1764;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub device_id: String,
    pub device_name: String,
    #[serde(default = "default_type", deserialize_with = "lenient_string")]
    pub device_type: String,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub protocol_version: i64,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub incoming_capabilities: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub outgoing_capabilities: Vec<String>,
    #[serde(
        default,
        deserialize_with = "lenient_port",
        skip_serializing_if = "Option::is_none"
    )]
    pub tcp_port: Option<u16>,
}

// The optional fields are read the way kdeconnect-android DeviceInfo.kt does (`getInt`,
// `getStringSet`), so one odd value from another implementation can't make the whole identity,
// and with it the device, disappear.

fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .unwrap_or(0))
}

fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        _ => default_type(),
    })
}

/// Strings kept, other scalars as their text, nulls dropped; anything but an array is empty.
fn lenient_strings<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let Value::Array(items) = Value::deserialize(d)? else {
        return Ok(vec![]);
    };
    Ok(items
        .into_iter()
        .filter_map(|v| match v {
            Value::Null => None,
            Value::String(s) => Some(s),
            other => Some(other.to_string()),
        })
        .collect())
}

/// A port that isn't a valid u16 is treated as absent; callers then refuse to dial it.
fn lenient_port<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<u16>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().and_then(|p| u16::try_from(p).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

fn default_type() -> String {
    "phone".into()
}

impl Identity {
    pub fn to_packet(&self) -> Packet {
        let body = serde_json::to_value(self).unwrap_or(Value::Null);
        Packet::new(IDENTITY, body)
    }

    pub fn from_packet(p: &Packet) -> Result<Self> {
        if p.kind != IDENTITY {
            return Err(Error::Protocol(format!(
                "expected identity, got {}",
                p.kind
            )));
        }
        let mut id: Identity = serde_json::from_value(Value::Object(p.body.clone()))?;
        if !is_valid_device_id(&id.device_id) {
            return Err(Error::Protocol("invalid device id".into()));
        }
        // kdeconnect-kde deviceinfo.h and kdeconnect-android DeviceInfo.kt
        // `isValidIdentityPacket`: a name that filters down to nothing makes the identity invalid.
        id.device_name = filter_name(&id.device_name);
        if id.device_name.is_empty() {
            return Err(Error::Protocol("identity without a device name".into()));
        }
        Ok(id)
    }
}

/// kdeconnect-kde:core/deviceinfo.h `isValidIdentifier`: ^[a-zA-Z0-9_-]{32,38}$
pub fn is_valid_device_id(id: &str) -> bool {
    (32..=38).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// kdeconnect-kde generates a UUID with '-' replaced by '_'.
pub fn new_device_id() -> String {
    uuid::Uuid::new_v4().to_string().replace('-', "_")
}

/// kdeconnect-kde:core/deviceinfo.h `filterName`: drop quoting/punctuation, cap at 32 chars.
fn filter_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !"\"',;:.!?()[]<>".contains(*c) && !c.is_control())
        .take(32)
        .collect();
    cleaned.trim().to_string()
}

/// Our own name: like `filter_name`, but never empty.
pub fn sanitize_name(name: &str) -> String {
    let cleaned = filter_name(name);
    if cleaned.is_empty() {
        "Unnamed device".into()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        let id = new_device_id();
        assert!(is_valid_device_id(&id), "{id}");
        assert!(!is_valid_device_id("short"));
        assert!(!is_valid_device_id(&"a/".repeat(18)));
    }

    #[test]
    fn identity_roundtrip_and_sanitize() {
        let id = Identity {
            device_id: new_device_id(),
            device_name: "Pixel (work)!".into(),
            device_type: "phone".into(),
            protocol_version: 8,
            incoming_capabilities: vec!["kdeconnect.ping".into()],
            outgoing_capabilities: vec![],
            tcp_port: Some(1716),
        };
        let back = Identity::from_packet(&id.to_packet()).ok();
        assert_eq!(back.map(|b| b.device_name), Some("Pixel work".into()));
    }

    #[test]
    fn odd_optional_fields_do_not_lose_the_identity() {
        let id = new_device_id();
        let p = Packet::from_line(
            format!(
                r#"{{"id":1,"type":"kdeconnect.identity","body":{{"deviceId":"{id}","deviceName":"Phone","deviceType":7,"protocolVersion":"8","incomingCapabilities":["kdeconnect.ping",5,null,{{"a":1}}],"outgoingCapabilities":"kdeconnect.ping","tcpPort":70000}}}}"#
            )
            .as_bytes(),
        );
        let got = p.and_then(|p| Identity::from_packet(&p));
        let got = match got {
            Ok(g) => g,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(got.protocol_version, 8);
        assert_eq!(got.device_type, "phone");
        assert_eq!(
            got.incoming_capabilities,
            vec!["kdeconnect.ping", "5", r#"{"a":1}"#]
        );
        assert!(got.outgoing_capabilities.is_empty());
        assert_eq!(got.tcp_port, None);
        // Still strict where it matters: the id.
        let bad = Packet::from_line(
            br#"{"id":1,"type":"kdeconnect.identity","body":{"deviceId":"../../etc/passwd_aaaaaaaaaaaaaaaaaaaaaa","deviceName":"x"}}"#,
        );
        assert!(bad.and_then(|p| Identity::from_packet(&p)).is_err());
    }

    #[test]
    fn identity_without_a_usable_name_is_refused() {
        let mut id = Identity {
            device_id: new_device_id(),
            device_name: " ?!.. ".into(),
            device_type: "phone".into(),
            protocol_version: 8,
            incoming_capabilities: vec![],
            outgoing_capabilities: vec![],
            tcp_port: None,
        };
        assert!(Identity::from_packet(&id.to_packet()).is_err());
        id.device_name = "Pixel".into();
        assert!(Identity::from_packet(&id.to_packet()).is_ok());
    }
}
