//! How each car's cockpit glass is built (INT_WINDSHIELD / INT_WINDOWS of the
//! interior mesh, LOD 0): the UV range, how u and v run over the sheet (the
//! game lays its dirt, sun haze and rain maps by these UVs), how many sheets
//! lie behind each other as the driver looks out, and which way they face.
//! One TSV row per section.
//!
//! cargo run --release --example windscreens -- <package.kspkg>...

use aceconv::car::fx;
use aceconv::io::kspkg::Pkg;
use aceconv::io::pb::Msg;
use std::collections::HashMap;

fn corr(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma).powi(2);
        bb += (y - mb).powi(2);
    }
    if aa * bb > 0.0 { ab / (aa * bb).sqrt() } else { 0.0 }
}

fn main() -> anyhow::Result<()> {
    println!("car\tsection\ttris\tu0\tu1\tv0\tv1\tu~x\tv~y\tlayers\tin_share\tx0\tx1\ty0\ty1\tz0\tz1\tmaterial");
    for a in std::env::args().skip(1) {
        let pkg = Pkg::open(std::path::Path::new(&a))?;
        for e in pkg.entries.iter().filter(|e| e.path.to_lowercase().ends_with("_interior.mesh") && !e.path.to_lowercase().contains("\\parts\\")) {
            let Some(top) = pkg.read(e).ok().and_then(|b| Msg::parse(&b).ok()) else { continue };
            let Some(lod) = top.subs(5).into_iter().next() else { continue };
            let car = e.path.split('\\').nth(2).unwrap_or("?");
            let (pos, uv) = (fx::stream(&lod, 5), fx::stream(&lod, 7));
            let idx: Vec<usize> = lod.bytes(11).map(|b| aceconv::io::pb::varints(b).into_iter().map(|x| x as usize).collect()).unwrap_or_default();
            for s in lod.subs(4) {
                let name = s.str(1).unwrap_or_default();
                if !name.to_uppercase().starts_with("INT_WIND") {
                    continue;
                }
                let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
                let Some(t) = idx.get(o..(o + c).min(idx.len())) else { continue };
                if t.len() < 3 || t.iter().any(|&v| v * 3 + 2 >= pos.len() || v * 2 + 1 >= uv.len()) {
                    continue;
                }
                let col = |st: &[f32], w: usize, k: usize| -> Vec<f64> { t.iter().map(|&v| st[v * w + k] as f64).collect() };
                let (x, y, z, u, v) = (col(&pos, 3, 0), col(&pos, 3, 1), col(&pos, 3, 2), col(&uv, 2, 0), col(&uv, 2, 1));
                let lo = |a: &[f64]| a.iter().copied().fold(f64::MAX, f64::min);
                let hi = |a: &[f64]| a.iter().copied().fold(f64::MIN, f64::max);
                // seen along the car: the windscreen; along x: side windows
                let front = name.to_uppercase().contains("WINDSHIELD");
                let (h, w) = if front { (&x, &y) } else { (&z, &y) };
                let (h0, w0) = (lo(h), lo(w));
                let cell = 0.02;
                let mut hit: HashMap<(i64, i64), u32> = HashMap::new();
                let (mut inn, mut all) = (0f64, 0f64);
                for k in (0..t.len()).step_by(3) {
                    let p: Vec<[f64; 2]> = (0..3).map(|j| [h[k + j] - h0, w[k + j] - w0]).collect();
                    let ar = 0.5 * ((p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]));
                    all += ar.abs();
                    if ar > 0.0 {
                        inn += ar;
                    }
                    if ar.abs() < 1e-9 {
                        continue;
                    }
                    let (a0, a1) = (p.iter().map(|q| q[0]).fold(f64::MAX, f64::min), p.iter().map(|q| q[0]).fold(f64::MIN, f64::max));
                    let (b0, b1) = (p.iter().map(|q| q[1]).fold(f64::MAX, f64::min), p.iter().map(|q| q[1]).fold(f64::MIN, f64::max));
                    for i in (a0 / cell) as i64..=(a1 / cell) as i64 {
                        for j in (b0 / cell) as i64..=(b1 / cell) as i64 {
                            let q = [(i as f64 + 0.5) * cell, (j as f64 + 0.5) * cell];
                            let e = |m: usize, n: usize| (p[n][0] - p[m][0]) * (q[1] - p[m][1]) - (p[n][1] - p[m][1]) * (q[0] - p[m][0]);
                            let (e0, e1, e2) = (e(0, 1), e(1, 2), e(2, 0));
                            if (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0) || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0) {
                                *hit.entry((i, j)).or_default() += 1;
                            }
                        }
                    }
                }
                let layers = if hit.is_empty() { 0.0 } else { hit.values().sum::<u32>() as f64 / hit.len() as f64 };
                println!("{car}\t{name}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:+.2}\t{:+.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{}",
                    t.len() / 3, lo(&u), hi(&u), lo(&v), hi(&v), corr(&u, if front { &x } else { &z }), corr(&v, &y), layers, inn / all.max(1e-9),
                    lo(&x), hi(&x), lo(&y), hi(&y), lo(&z), hi(&z), s.str(4).or_else(|| s.str(5)).unwrap_or_default());
            }
        }
    }
    Ok(())
}
