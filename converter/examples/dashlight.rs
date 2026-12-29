//! How much of each car's lit dash parts glow: every interior material with
//! an emissive map, the map's linear brightness (mean, share of texels over
//! 0.2), times the material's intensity, and the colour map's for comparison.
//! Stock dials light their figures only; a dial whose whole face glows
//! blooms at night.
//!
//! cargo run --release --example dashlight -- <name regex | .> <package.kspkg>...

use aceconv::io::kspkg::Pkg;
use aceconv::io::material::{get_prop, get_slot};
use aceconv::io::pb::Msg;
use aceconv::stats::albedo::texture_mip;
use std::collections::HashMap;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let want = regex::Regex::new(&format!("(?i){}", a[0]))?;
    println!("car\tmaterial\tintensity\tcolour\tglow_mean\tglow_share\tface_mean\tglow_x_intensity\tmap");
    for p in &a[1..] {
        let pkg = Pkg::open(std::path::Path::new(p))?;
        let by: HashMap<String, usize> = pkg.entries.iter().enumerate().map(|(i, e)| (e.path.to_lowercase(), i)).collect();
        let look = |t: &str| -> Option<(f64, f64)> {
            let t = t.to_lowercase();
            let head = pkg.read(&pkg.entries[*by.get(&t)?]).ok()?;
            let mips = pkg.read(&pkg.entries[*by.get(&format!("{t}mips"))?]).ok()?;
            let page = |i: usize| mips.get(i * 65536..((i + 1) * 65536).min(mips.len())).map(|s| s.to_vec());
            let (_, _, px, srgb) = texture_mip(&head, &page, 256)?;
            let lin = |c: u8| { let v = c as f64 / 255.0; if !srgb { v } else if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            let v: Vec<f64> = px.iter().map(|c| lin(c[0]).max(lin(c[1])).max(lin(c[2]))).collect();
            Some((v.iter().sum::<f64>() / v.len() as f64, v.iter().filter(|x| **x > 0.2).count() as f64 / v.len() as f64))
        };
        for e in pkg.entries.iter().filter(|e| { let l = e.path.to_lowercase(); l.starts_with("content\\cars\\") && l.contains("\\materials\\int_") && l.ends_with(".material") }) {
            let name = e.path.rsplit('\\').next().unwrap_or("");
            if !want.is_match(name) {
                continue;
            }
            let Some(m) = pkg.read(e).ok().and_then(|b| Msg::parse(&b).ok()) else { continue };
            let one = |n: &str| get_prop(&m, n, 1).map(|v| v[0]).unwrap_or(0.0);
            let k = one("Base_EmissiveIntensity");
            if one("Base_HasEmissiveMap") < 0.5 || k <= 0.0 {
                continue;
            }
            let Some(map) = get_slot(&m, "Base_EmissiveMap") else { continue };
            let Some((g, s)) = look(&map) else { continue };
            let face = get_slot(&m, "Base_BaseColorMap").and_then(|t| look(&t)).map(|x| x.0).unwrap_or(-1.0);
            let c = get_prop(&m, "Base_EmissiveColor", 4).unwrap_or(vec![1.0; 3]);
            println!("{}\t{name}\t{k:.2}\t{:.2},{:.2},{:.2}\t{g:.4}\t{s:.3}\t{face:.4}\t{:.4}\t{}", e.path.split('\\').nth(2).unwrap_or("?"), c[0], c[1], c[2], g * k as f64, map.rsplit('\\').next().unwrap_or(""));
        }
    }
    Ok(())
}
