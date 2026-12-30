//! How many sheets of glass and window print the driver looks through at the
//! windscreen: per car, over the area of the interior's INT_WINDSHIELD seen
//! along the car, the mean number of triangles facing out and facing in for
//! every EXT_WINDOWS* / EXT_BANNER* section of the exterior mesh (LOD 0).
//! A sheet that faces in is drawn between the driver and the road.
//!
//! cargo run --release --example glasslayers -- <package.kspkg>...

use aceconv::car::fx;
use aceconv::io::kspkg::Pkg;
use aceconv::io::pb::Msg;
use std::collections::{BTreeMap, HashMap, HashSet};

const CELL: f32 = 0.02;

struct Sheet {
    name: String,
    /// (x, y, z) per corner
    tris: Vec<[[f32; 3]; 3]>,
}

fn sheets(mesh: &[u8], want: &dyn Fn(&str) -> bool) -> Vec<Sheet> {
    let Some(lod) = Msg::parse(mesh).ok().and_then(|t| t.subs(5).into_iter().next()) else { return vec![] };
    let pos = fx::stream(&lod, 5);
    let idx: Vec<usize> = lod.bytes(11).map(|b| aceconv::io::pb::varints(b).into_iter().map(|x| x as usize).collect()).unwrap_or_default();
    lod.subs(4).iter().filter_map(|s| {
        let name = s.str(1).unwrap_or_default().to_uppercase();
        if !want(&name) {
            return None;
        }
        let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
        let tris = idx.get(o..(o + c).min(idx.len()))?.chunks_exact(3).filter(|t| t.iter().all(|&v| v * 3 + 2 < pos.len()))
            .map(|t| [0, 1, 2].map(|j| [0, 1, 2].map(|k| pos[t[j] * 3 + k]))).collect();
        Some(Sheet { name, tris })
    }).collect()
}

/// Grid cells (x, y) a triangle covers, and whether it faces the front (+z).
fn cells(t: &[[f32; 3]; 3], mut f: impl FnMut((i32, i32))) -> bool {
    let e = |a: &[f32; 3], b: &[f32; 3], q: [f32; 2]| (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
    let ar = e(&t[0], &t[1], [t[2][0], t[2][1]]);
    let r = |k: usize| (t.iter().map(|p| p[k]).fold(f32::MAX, f32::min), t.iter().map(|p| p[k]).fold(f32::MIN, f32::max));
    let ((a0, a1), (b0, b1)) = (r(0), r(1));
    for i in (a0 / CELL).floor() as i32..=(a1 / CELL).floor() as i32 {
        for j in (b0 / CELL).floor() as i32..=(b1 / CELL).floor() as i32 {
            let q = [(i as f32 + 0.5) * CELL, (j as f32 + 0.5) * CELL];
            let s = [e(&t[0], &t[1], q), e(&t[1], &t[2], q), e(&t[2], &t[0], q)];
            if s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0) {
                f((i, j));
            }
        }
    }
    ar > 0.0
}

fn main() -> anyhow::Result<()> {
    println!("car\tsection\tfront_face\tback_face");
    for a in std::env::args().skip(1) {
        let pkg = Pkg::open(std::path::Path::new(&a))?;
        let mut by_car: BTreeMap<String, [Option<Vec<u8>>; 2]> = BTreeMap::new();
        for e in &pkg.entries {
            let l = e.path.to_lowercase();
            let Some(k) = ["_interior.mesh", "_exterior.mesh"].iter().position(|x| l.ends_with(x)) else { continue };
            if l.contains("\\parts\\") || !l.starts_with("content\\cars\\") {
                continue;
            }
            let car = l.split('\\').nth(2).unwrap_or("?").to_string();
            by_car.entry(car).or_default()[k] = pkg.read(e).ok();
        }
        for (car, [int, ext]) in by_car {
            let (Some(int), Some(ext)) = (int, ext) else { continue };
            let mut screen: HashSet<(i32, i32)> = HashSet::new();
            let mut z = (f32::MAX, f32::MIN);
            for s in sheets(&int, &|n| n.starts_with("INT_WINDSHIELD")) {
                for t in &s.tris {
                    cells(t, |c| { screen.insert(c); });
                    for p in t {
                        z = (z.0.min(p[2]), z.1.max(p[2]));
                    }
                }
            }
            if screen.is_empty() {
                println!("{car}\t(no INT_WINDSHIELD)");
                continue;
            }
            for s in sheets(&ext, &|n| n.starts_with("EXT_WIND") || n.starts_with("EXT_BANNER")) {
                let mut n: HashMap<bool, u32> = HashMap::new();
                for t in s.tris.iter().filter(|t| t.iter().all(|p| p[2] > z.0 - 0.15 && p[2] < z.1 + 0.15)) {
                    let mut c = 0;
                    let front = cells(t, |x| c += screen.contains(&x) as u32);
                    *n.entry(front).or_default() += c;
                }
                let share = |f: bool| *n.get(&f).unwrap_or(&0) as f64 / screen.len() as f64;
                println!("{car}\t{}\t{:.2}\t{:.2}", s.name, share(true), share(false));
            }
        }
    }
    Ok(())
}
