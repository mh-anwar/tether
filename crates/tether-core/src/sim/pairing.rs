//! The phone's view of pairing. Only a completed pair survives a disconnect.
use crate::{service::clock_close_enough, Packet, PairState};
use std::{fs, io, path::PathBuf};

pub(super) struct Pairing {
    state: PairState,
    marker: PathBuf,
}

impl Pairing {
    pub fn load(marker: PathBuf) -> Self {
        let state = if marker.exists() {
            PairState::Paired
        } else {
            PairState::Unpaired
        };
        Self { state, marker }
    }

    pub fn paired(&self) -> bool {
        self.state == PairState::Paired
    }

    // kdeconnect-android PairingHandler.kt `packetReceived`: a second request on a paired
    // link first forgets the old pairing. Only a request we still have open can be accepted.
    pub fn receive(&mut self, p: &Packet) -> io::Result<()> {
        let next = match self.state {
            _ if p.bool("pair") != Some(true) => PairState::Unpaired,
            PairState::RequestedByUs => PairState::Paired,
            PairState::RequestedByPeer => return Ok(()),
            _ if p.i64("timestamp").is_some_and(clock_close_enough) => PairState::RequestedByPeer,
            _ => PairState::Unpaired,
        };
        self.set(next)
    }

    pub fn send(&mut self, p: &mut Packet) -> io::Result<()> {
        let next = if p.bool("pair") != Some(true) {
            PairState::Unpaired
        } else if self.state == PairState::RequestedByPeer {
            // PairingHandler.kt `requestPairing` accepts a crossed request without a timestamp.
            p.body.remove("timestamp");
            PairState::Paired
        } else {
            // Tests also simulate a phone reset by asking again while paired.
            PairState::RequestedByUs
        };
        self.set(next)
    }

    fn set(&mut self, next: PairState) -> io::Result<()> {
        if next == PairState::Paired {
            fs::write(&self.marker, b"1")?;
        } else if self.paired() {
            fs::remove_file(&self.marker)?;
        }
        self.state = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{packet::now_millis, service::PAIR};
    use serde_json::json;

    #[test]
    fn new_request_forgets_a_completed_pair_even_after_reconnect() -> io::Result<()> {
        let marker = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let mut phone = Pairing::load(marker.clone());
        let request = Packet::new(PAIR, json!({"pair":true, "timestamp":now_millis()/1000}));
        let accept = Packet::new(PAIR, json!({"pair":true}));
        phone.send(&mut request.clone())?;
        phone.receive(&accept)?;
        assert!(Pairing::load(marker.clone()).paired());
        phone.receive(&request)?;
        assert_eq!(phone.state, PairState::RequestedByPeer);
        assert!(!marker.exists());
        let mut reply = request.clone();
        phone.send(&mut reply)?;
        assert!(!reply.body.contains_key("timestamp"));
        let mut reconnected = Pairing::load(marker.clone());
        assert!(reconnected.paired());
        reconnected.receive(&request)?;
        assert_eq!(reconnected.state, PairState::RequestedByPeer);
        assert!(!marker.exists());
        Ok(())
    }
}
