//! Which way the stock side / rear glass is unwrapped: per car, mesh side
//! (exterior / interior) and pane group (left, right, back), the correlation
//! and slope of u and v against the pane's own axes (z or x, and y).
//!
//! cargo run --release --example windowuv -- <package.kspkg>

use aceconv::car::fx;
use aceconv::io::kspkg::Pkg;
use aceconv::io::pb::Msg;

fn fit(a: &[f64], b: &[f64]) -> (f64, f64) {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma).powi(2);
        bb += (y - mb).powi(2);
    }
    (if aa * bb > 0.0 { ab / (aa * bb).sqrt() } else { 0.0 }, if aa > 0.0 { ab / aa } else { 0.0 })
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let pkg = Pkg::open(std::path::Path::new(&a[0]))?;
    println!("car\tmesh\tpane\ttris\tu_r\tu_slope\tv_r\tv_slope");
    for e in pkg.entries.iter() {
        let p = e.path.to_lowercase();
        let side = if p.ends_with("_interior.mesh") { "INT_WINDOWS" } else if p.ends_with("_exterior.mesh") { "EXT_WINDOWS" } else { continue };
        let Some(top) = pkg.read(e).ok().and_then(|b| Msg::parse(&b).ok()) else { continue };
        let Some(lod) = top.subs(5).into_iter().next() else { continue };
        let (pos, uv) = (fx::stream(&lod, 5), fx::stream(&lod, 7));
        let idx: Vec<usize> = lod.bytes(11).map(|b| aceconv::io::pb::varints(b).into_iter().map(|x| x as usize).collect()).unwrap_or_default();
        for s in lod.subs(4).iter().filter(|s| s.str(1).unwrap_or_default().eq_ignore_ascii_case(side)) {
            let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
            let Some(t) = idx.get(o..(o + c).min(idx.len())) else { continue };
            let mut g: [Vec<[f64; 4]>; 4] = Default::default();
            for k in t.chunks_exact(3) {
                let q: Vec<[f64; 3]> = k.iter().map(|&v| [0, 1, 2].map(|j| pos[v * 3 + j] as f64)).collect();
                let (m, n) = ([0, 1, 2].map(|j| q[1][j] - q[0][j]), [0, 1, 2].map(|j| q[2][j] - q[0][j]));
                let nn = [m[1] * n[2] - m[2] * n[1], m[2] * n[0] - m[0] * n[2], m[0] * n[1] - m[1] * n[0]];
                let cz = (q[0][2] + q[1][2] + q[2][2]) / 3.0;
                let cx = (q[0][0] + q[1][0] + q[2][0]) / 3.0;
                let w = if nn[0].abs() > nn[2].abs() { if cx > 0.0 { 0 } else { 1 } } else if cz < 0.0 { 2 } else { 3 };
                for (j, &v) in k.iter().enumerate() {
                    g[w].push([if w < 2 { q[j][2] } else { q[j][0] }, q[j][1], uv[v * 2] as f64, uv[v * 2 + 1] as f64]);
                }
            }
            for (w, r) in g.iter().enumerate().filter(|(_, r)| r.len() >= 24) {
                let c = |k: usize| r.iter().map(|x| x[k]).collect::<Vec<_>>();
                let ((ur, us), (vr, vs)) = (fit(&c(0), &c(2)), fit(&c(1), &c(3)));
                println!("{}\t{side}\t{}\t{}\t{ur:+.2}\t{us:+.3}\t{vr:+.2}\t{vs:+.3}", e.path.split('\\').nth(2).unwrap_or("?"), ["left", "right", "back", "front"][w], r.len() / 3);
            }
        }
    }
    Ok(())
}
