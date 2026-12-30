//! The outer-glass rule (`car::panes::one_sheet`) tried on finished cars: per
//! car, the triangles of EXT_WINDOWS it would take out as facing the driver,
//! as cockpit glass, or as doubled. Stock cars are built the way the rule
//! wants them, so it should find next to nothing there; a converted car has
//! been through it, so nothing at all. Also the bones the cockpit's windows
//! hang on (`bone x triangles`): the cockpit's root, or a door's.
//!
//! cargo run --release --example glasscheck -- <package.kspkg>...

use aceconv::car::fx;
use aceconv::car::geometry::{Geo, Vert};
use aceconv::car::panes::one_sheet;
use aceconv::io::kspkg::Pkg;
use aceconv::io::pb::{varints, Msg};
use std::collections::BTreeMap;

fn glass(mesh: &[u8], want: &dyn Fn(&str) -> bool) -> Geo {
    let mut g = Geo::default();
    let Some(lod) = Msg::parse(mesh).ok().and_then(|t| t.subs(5).into_iter().next()) else { return g };
    let pos = fx::stream(&lod, 5);
    g.verts = pos.chunks_exact(3).map(|p| Vert { pos: [p[0], p[1], p[2]], ..Default::default() }).collect();
    let idx: Vec<u32> = lod.bytes(11).map(|b| varints(b).into_iter().map(|x| x as u32).collect()).unwrap_or_default();
    for s in lod.subs(4) {
        if want(&s.str(1).unwrap_or_default().to_uppercase()) {
            let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
            g.idx.extend(idx.get(o..(o + c).min(idx.len())).unwrap_or(&[]).iter().filter(|v| (**v as usize) < g.verts.len()));
        }
    }
    g.idx.truncate(g.idx.len() / 3 * 3);
    g
}

/// Triangles of INT_WINDOWS per bone.
fn bones(mesh: &[u8]) -> String {
    let Some(lod) = Msg::parse(mesh).ok().and_then(|t| t.subs(5).into_iter().next()) else { return String::new() };
    let names: Vec<String> = lod.subs(12).iter().map(|b| b.str(1).unwrap_or_default()).collect();
    let on = fx::stream(&lod, 10);
    let idx: Vec<usize> = lod.bytes(11).map(|b| varints(b).into_iter().map(|x| x as usize).collect()).unwrap_or_default();
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for s in lod.subs(4).iter().filter(|s| s.str(1).unwrap_or_default().eq_ignore_ascii_case("INT_WINDOWS")) {
        let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
        for t in idx.get(o..(o + c).min(idx.len())).unwrap_or(&[]).chunks_exact(3) {
            let b = on.get(t[0] * 4).copied().unwrap_or(0.0) as usize;
            *n.entry(names.get(b).cloned().unwrap_or_else(|| format!("bone {b}"))).or_default() += 1;
        }
    }
    n.iter().map(|(b, n)| format!("{b} x {n}")).collect::<Vec<_>>().join(", ")
}

fn main() -> anyhow::Result<()> {
    println!("car\ttris\tfacing_in\tto_cockpit\tdoubled\tcockpit_windows_on");
    for a in std::env::args().skip(1) {
        let pkg = Pkg::open(std::path::Path::new(&a))?;
        let mut by: BTreeMap<String, [Option<Vec<u8>>; 2]> = BTreeMap::new();
        for e in &pkg.entries {
            let l = e.path.to_lowercase();
            let Some(k) = ["_interior.mesh", "_exterior.mesh"].iter().position(|x| l.ends_with(x)) else { continue };
            if l.starts_with("content\\cars\\") && !l.contains("\\parts\\") {
                by.entry(l.split('\\').nth(2).unwrap_or("?").to_string()).or_default()[k] = pkg.read(e).ok();
            }
        }
        for (car, [int, ext]) in by {
            let (Some(int), Some(ext)) = (int, ext) else { continue };
            let whole = int.clone();
            let inner = glass(&int, &|n| n.starts_with("INT_WINDSHIELD") || n == "INT_WINDOWS");
            let mut g = glass(&ext, &|n| n == "EXT_WINDOWS");
            let n = g.tris();
            // the driver sits about here in every stock car: under the middle of the glass
            let (lo, hi) = g.idx.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), v| {
                let p = g.verts[*v as usize].pos;
                ([0, 1, 2].map(|c| lo[c].min(p[c])), [0, 1, 2].map(|c| hi[c].max(p[c])))
            });
            let (int, inn, doubled) = one_sheet(&mut g, &inner, [0.0, lo[1], (lo[2] + hi[2]) / 2.0]);
            println!("{car}\t{n}\t{inn}\t{}\t{doubled}\t{}", int.tris(), bones(&whole));
        }
    }
    Ok(())
}
