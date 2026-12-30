//! Dash lights the game can switch.
//!
//! The shader finds a light's mask by the input `LedMask` and its brightness
//! by `Led01`..`Led26` (inputs, field 4, beside the picture slot, field 5).
//! Without the first there is no mask to it and the part shows as painted,
//! fully lit, whatever the `.carledsystem` says. 150 of 158 stock LED
//! materials have all 27; every car converted before 30 Dec 2026 had none.
//! Ours only: a handful of stale stock materials would fail it.
//!
//! And the mask must be the material's own: one built on another (field 20)
//! takes the parent's unless its list (field 22) marks it with a 1. Every
//! light converted up to 30 Dec 2026 ran on the stock mask.
//!
//! A light meant to be black while off (its base colour) shows its picture
//! all the same unless `Modulation_BaseBaseColor` is on.

use std::collections::{BTreeMap, HashSet};

use crate::io::material::{get_prop, get_slot};
use crate::io::pb::Msg;

/// What is wrong with the LED materials of a converted car.
pub fn check(files: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let (mut bad, mut borrowed, mut shown): (Vec<String>, Vec<String>, Vec<String>) = Default::default();
    for (path, body) in files.iter().filter(|(p, _)| p.to_lowercase().ends_with(".material")) {
        let Ok(m) = Msg::parse(body) else { continue };
        if m.str(1).as_deref() != Some("VehicleLed") || get_slot(&m, "LedMask").is_none() {
            continue;
        }
        let name = path.rsplit('\\').next().unwrap_or(path).to_string();
        let has: HashSet<String> = m.subs(4).iter().filter_map(|p| p.str(1)).collect();
        if !has.contains("LedMask") || (1..=26).any(|k| !has.contains(&format!("Led{k:02}"))) {
            bad.push(name.clone());
        }
        let own = m.subs(22).iter().any(|l| l.str(1).as_deref() == Some("LedMask") && l.varint(2) == Some(1));
        if m.str(20).is_some_and(|p| !p.is_empty()) && !own {
            borrowed.push(name.clone());
        }
        let on = |n: &str| get_prop(&m, n, 1).is_some_and(|v| v[0] > 0.5);
        let dark = get_prop(&m, "Base_Basecolor", 4).is_some_and(|v| v.iter().take(3).all(|x| *x <= 0.05));
        if dark && on("Base_HasBaseColorMap") && !on("Modulation_BaseBaseColor") {
            shown.push(name);
        }
    }
    let mut out = Vec::new();
    if !bad.is_empty() {
        out.push(format!("dash lights: {} LED material(s) without their switch inputs, lit for good in the game: {}", bad.len(), bad.join(", ")));
    }
    if !borrowed.is_empty() {
        out.push(format!("dash lights: {} LED material(s) on their parent's mask and pictures, not their own: {}", borrowed.len(), borrowed.join(", ")));
    }
    if !shown.is_empty() {
        out.push(format!("dash lights: {} LED material(s) meant to be dark while off show their picture: {}", shown.len(), shown.join(", ")));
    }
    out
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
        // built on a stock material: the mask has to be marked as its own
        let child = |own: u64| {
            let (mut c, mut l) = (m.clone(), Msg::default());
            c.set_str(20, "content\\cars\\common_assets\\x.material");
            l.set_str(1, "LedMask");
            l.set_varint(2, own);
            c.push(22, crate::io::pb::Val::Msg(l));
            c
        };
        assert_eq!((run(&child(0)).len(), run(&child(1)).len()), (1, 0));
        // black while off: the picture has to be multiplied by the black
        let mut b = m.clone();
        set_prop(&mut b, "Base_HasBaseColorMap", &[1.0]);
        set_prop(&mut b, "Base_Basecolor", &[0.0, 0.0, 0.0, 0.0]);
        assert!(run(&b).len() == 1 && run(&b)[0].contains("dark while off"));
        // a lamp in its own colours may show them
        set_prop(&mut b, "Base_Basecolor", &[0.4, 0.4, 0.4, 0.0]);
        assert!(run(&b).is_empty());
        set_prop(&mut b, "Base_Basecolor", &[0.05, 0.05, 0.05, 0.0]);
        assert_eq!(run(&b).len(), 1);
        set_prop(&mut b, "Modulation_BaseBaseColor", &[1.0]);
        assert!(run(&b).is_empty());
        // no mask, or another shader: nothing to switch
        set_slot(&mut m, "LedMask", "");
        assert!(run(&m).is_empty());
    }
}
