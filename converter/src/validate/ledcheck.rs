//! Dash lights the game can switch.
//!
//! The shader finds a light's mask by the input `LedMask` and its brightness
//! by `Led01`..`Led26` (inputs, field 4, beside the picture slot, field 5).
//! Without the first there is no mask to it and the part shows as painted,
//! fully lit, whatever the `.carledsystem` says. 150 of 158 stock LED
//! materials have all 27; every car converted before 30 Dec 2026 had none.
//! Ours only: a handful of stale stock materials would fail it.

use std::collections::{BTreeMap, HashSet};

use crate::io::material::get_slot;
use crate::io::pb::Msg;

/// What is wrong with the LED materials of a converted car.
pub fn check(files: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let mut bad: Vec<String> = Vec::new();
    for (path, body) in files.iter().filter(|(p, _)| p.to_lowercase().ends_with(".material")) {
        let Ok(m) = Msg::parse(body) else { continue };
        if m.str(1).as_deref() != Some("VehicleLed") || get_slot(&m, "LedMask").is_none() {
            continue;
        }
        let has: HashSet<String> = m.subs(4).iter().filter_map(|p| p.str(1)).collect();
        if !has.contains("LedMask") || (1..=26).any(|k| !has.contains(&format!("Led{k:02}"))) {
            bad.push(path.rsplit('\\').next().unwrap_or(path).to_string());
        }
    }
    if bad.is_empty() {
        return Vec::new();
    }
    vec![format!("dash lights: {} LED material(s) without their switch inputs, lit for good in the game: {}", bad.len(), bad.join(", "))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::material::{set_prop, set_slot};

    #[test]
    fn a_light_without_its_inputs_is_an_error() {
        let mut m = Msg::default();
        m.set_str(1, "VehicleLed");
        set_slot(&mut m, "LedMask", "content\\cars\\ks_x\\texture\\leds\\led_mask_01.texture");
        let run = |m: &Msg| check(&BTreeMap::from([("content\\cars\\ks_x\\materials\\INT_LED.material".to_string(), m.encode())]));
        assert!(run(&m).len() == 1 && run(&m)[0].contains("INT_LED.material"));
        for k in 1..=26 {
            set_prop(&mut m, &format!("Led{k:02}"), &[0.0]);
        }
        assert_eq!(run(&m).len(), 1);
        set_prop(&mut m, "LedMask", &[]);
        assert!(run(&m).is_empty());
        // no mask, or another shader: nothing to switch
        set_slot(&mut m, "LedMask", "");
        assert!(run(&m).is_empty());
    }
}
