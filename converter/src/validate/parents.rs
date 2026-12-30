//! A picture of the car's own that the game never shows.
//!
//! A material built on another (field 20) has only what its lists mark with a
//! 1 (field 21 parameters, field 22 texture slots); the rest comes from the
//! parent. Every car converted up to 30 Dec 2026 had its brake disc pictures
//! written into a child of a stock disc and unmarked: the game drew that
//! one's, two discs side by side, squashed onto each disc.

use std::collections::BTreeMap;

use crate::io::material::{get_slot, is_own};
use crate::io::pb::Msg;

/// The materials of car `id` with pictures from its own folders that the
/// game takes from the parent instead.
pub fn check(files: &BTreeMap<String, Vec<u8>>, id: &str) -> Vec<String> {
    let own = format!("content\\cars\\{}\\", id.to_lowercase());
    let mut out = Vec::new();
    for (path, body) in files.iter().filter(|(p, _)| p.to_lowercase().ends_with(".material")) {
        let Ok(m) = Msg::parse(body) else { continue };
        if m.str(20).is_none_or(|p| p.is_empty()) {
            continue;
        }
        let lost: Vec<String> = m.subs(5).iter().filter_map(|s| s.str(1))
            .filter(|n| get_slot(&m, n).is_some_and(|p| p.to_lowercase().starts_with(&own)) && !is_own(&m, 22, n)).collect();
        if !lost.is_empty() {
            out.push(format!("{}: {} never shown, the game takes the parent material's ({})", path.rsplit('\\').next().unwrap_or(path), lost.join(", "), m.str(20).unwrap_or_default()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::material::set_slot;
    use crate::io::pb::Val;

    #[test]
    fn a_picture_the_parent_hides_is_refused() {
        let car = |parent: bool, marked: bool, picture: &str| {
            let mut m = Msg::default();
            m.set_str(1, "VehicleDisc");
            set_slot(&mut m, "Base_BaseColorMap", picture);
            if parent {
                m.set_str(20, "content\\cars\\common_assets\\parts\\discs\\a.material");
            }
            let mut l = Msg::default();
            l.set_str(1, "Base_BaseColorMap");
            l.set_varint(2, marked as u64);
            m.push(22, Val::Msg(l));
            check(&[("content\\cars\\x\\materials\\EXT_DISC.material".to_string(), m.encode())].into_iter().collect(), "X").len()
        };
        let own = "content\\cars\\x\\texture\\disc.texture";
        assert_eq!(car(true, false, own), 1);
        // marked, alone, or the common picture anyway
        assert_eq!(car(true, true, own) + car(false, false, own), 0);
        assert_eq!(car(true, false, "content\\cars\\common_assets\\glass\\dirt.texture"), 0);
    }
}
