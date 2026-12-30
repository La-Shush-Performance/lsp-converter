//! Every section of a finished car's meshes (LOD 0) with triangles inside a
//! box: the section, how many triangles, their bounds and the UVs they use.
//! For telling which material a part seen in game really has (a lit strip
//! over a display).
//!
//! cargo run --release --example sectionat -- <package.kspkg> x0 x1 y0 y1 z0 z1 [mesh path substring] [tris]
//! "tris" lists every triangle's middle and UV too.

use aceconv::car::fx;
use aceconv::io::pb::{varints, Msg};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let q: Vec<f32> = a[1..7].iter().map(|v| v.parse().unwrap_or(0.0)).collect();
    let each = a.get(8).is_some_and(|s| s == "tris");
    let want = a.get(7).map(|s| s.to_lowercase()).unwrap_or_default();
    for (path, body) in aceconv::io::kspkg::read(std::path::Path::new(&a[0]), ".mesh")? {
        if !path.ends_with(".mesh") || !path.to_lowercase().contains(&want) {
            continue;
        }
        let Some(lod) = Msg::parse(&body).ok().and_then(|t| t.subs(5).into_iter().next()) else { continue };
        let (pos, uv) = (fx::stream(&lod, 5), fx::stream(&lod, 7));
        let idx: Vec<usize> = lod.bytes(11).map(|b| varints(b).into_iter().map(|x| x as usize).collect()).unwrap_or_default();
        for s in lod.subs(4) {
            let (o, c) = (s.varint(2).unwrap_or(0) as usize, s.varint(3).unwrap_or(0) as usize);
            let (mut n, mut lo, mut hi) = (0, [f32::MAX; 5], [f32::MIN; 5]);
            for t in idx.get(o..(o + c).min(idx.len())).unwrap_or(&[]).chunks_exact(3) {
                let mid = [0, 1, 2].map(|k| t.iter().map(|&v| pos.get(v * 3 + k).copied().unwrap_or(f32::NAN)).sum::<f32>() / 3.0);
                if !(0..3).all(|k| mid[k] >= q[k * 2] && mid[k] <= q[k * 2 + 1]) {
                    continue;
                }
                n += 1;
                if each {
                    let at = |k: usize| t.iter().map(|&v| uv.get(v * 2 + k).copied().unwrap_or(0.0)).sum::<f32>() / 3.0;
                    println!("  {} {:.4} {:.4} {:.4}  uv {:.3} {:.3}", s.str(1).unwrap_or_default(), mid[0], mid[1], mid[2], at(0), at(1));
                }
                for &v in t {
                    for k in 0..5 {
                        let x = if k < 3 { pos[v * 3 + k] } else { uv.get(v * 2 + k - 3).copied().unwrap_or(0.0) };
                        lo[k] = lo[k].min(x);
                        hi[k] = hi[k].max(x);
                    }
                }
            }
            if n > 0 {
                println!("{:<28} {:<26} {n:>5} of {:>6} tris  x {:.3}..{:.3} y {:.3}..{:.3} z {:.4}..{:.4}  uv {:.3}..{:.3}, {:.3}..{:.3}",
                    path.rsplit('\\').next().unwrap_or(&path), s.str(1).unwrap_or_default(), c / 3, lo[0], hi[0], lo[1], hi[1], lo[2], hi[2], lo[3], hi[3], lo[4], hi[4]);
            }
        }
    }
    Ok(())
}
