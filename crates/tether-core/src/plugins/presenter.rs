use crate::Packet;
use serde_json::json;
pub const TYPE: &str = "kdeconnect.presenter";
pub fn parse(p: &Packet) -> Option<super::mousepad::Input> {
    if p.kind != TYPE {
        return None;
    }
    if p.bool("stop") == Some(true) {
        return Some(super::mousepad::Input::default());
    }
    let mut input = super::mousepad::parse(&Packet::new(super::mousepad::REQUEST, json!(p.body)))?;
    // Android's PresenterActivity sends gyroscope deltas times 0.03: fractions of the screen.
    input.screen_fraction = true;
    input.dx = input.dx.clamp(-1., 1.);
    input.dy = input.dy.clamp(-1., 1.);
    Some(input)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packets() {
        assert_eq!(
            parse(&Packet::new(TYPE, json!({"dx":0.2}))).map(|i| i.dx),
            Some(0.2)
        );
        assert_eq!(
            parse(&Packet::new(TYPE, json!({"stop":true,"dx":2}))).map(|i| i.dx),
            Some(0.)
        );
        let i = parse(&Packet::new(TYPE, json!({"dx": 0.01, "dy": -0.02})));
        assert_eq!(i.map(|i| i.motion(1000.)), Some((10., -20.)));
        let i = parse(&Packet::new(TYPE, json!({"dx": 50.0})));
        assert_eq!(i.map(|i| i.motion(1000.)), Some((1000., 0.)));
        let i = super::super::mousepad::parse(&Packet::new(
            super::super::mousepad::REQUEST,
            json!({"dx": 3.0}),
        ));
        assert_eq!(i.map(|i| i.motion(1000.)), Some((3., 0.)));
    }
}
