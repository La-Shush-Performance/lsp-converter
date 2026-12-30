//! How brightly the lit figures of a cockpit's dials, switches and screens
//! glow per texel: every interior material with an emissive map (or a picture
//! lit by its own colours), the share of texels that glow at all, the 50 / 90 /
//! 99 % level of those times the material's intensity, and the share of
//! texels that are nearly but not quite black (the haze that shows at night,
//! when the game's exposure opens up).
//!
//! cargo run --release --example litlevel -- <package.kspkg>...

use aceconv::io::kspkg::Pkg;
use aceconv::io::material::{get_prop, get_slot};
use aceconv::io::pb::Msg;
use aceconv::stats::albedo::texture_mip;
use std::collections::HashMap;

fn main() -> anyhow::Result<()> {
    println!("car\tmaterial\tintensity\town_colours\tlit_share\tp50\tp90\tp99\thaze_share\tmap");
    for p in std::env::args().skip(1) {
        let pkg = Pkg::open(std::path::Path::new(&p))?;
        let by: HashMap<String, usize> = pkg.entries.iter().enumerate().map(|(i, e)| (e.path.to_lowercase(), i)).collect();
        for e in pkg.entries.iter().filter(|e| { let l = e.path.to_lowercase(); l.starts_with("content\\cars\\") && l.contains("\\materials\\int_") && l.ends_with(".material") }) {
            let Some(m) = pkg.read(e).ok().and_then(|b| Msg::parse(&b).ok()) else { continue };
            let one = |n: &str| get_prop(&m, n, 1).map(|v| v[0]).unwrap_or(0.0);
            let k = one("Base_EmissiveIntensity") as f64;
            let own = one("Base_HasEmissiveMap") < 0.5 && one("Base_EmissiveIsBaseColorAndEmissiveMapMasks") > 0.5;
            if k <= 0.0 || !(own || one("Base_HasEmissiveMap") > 0.5) {
                continue;
            }
            let Some(map) = get_slot(&m, if own { "Base_BaseColorMap" } else { "Base_EmissiveMap" }).filter(|s| !s.is_empty()) else { continue };
            let t = map.to_lowercase();
            let (Some(h), Some(mp)) = (by.get(&t), by.get(&format!("{t}mips"))) else { continue };
            let (Ok(head), Ok(mips)) = (pkg.read(&pkg.entries[*h]), pkg.read(&pkg.entries[*mp])) else { continue };
            let page = |i: usize| mips.get(i * 65536..((i + 1) * 65536).min(mips.len())).map(|s| s.to_vec());
            let Some((_, _, px, srgb)) = texture_mip(&head, &page, 512) else { continue };
            let lin = |c: u8| { let v = c as f64 / 255.0; if !srgb { v } else if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            let c = get_prop(&m, "Base_EmissiveColor", 4).filter(|_| !own).unwrap_or(vec![1.0; 4]);
            let all: Vec<f64> = px.iter().map(|x| (0..3).map(|i| lin(x[i]) * c[i] as f64).fold(0.0, f64::max)).collect();
            let mut lit: Vec<f64> = all.iter().copied().filter(|v| *v > 0.05).collect();
            lit.sort_by(f64::total_cmp);
            let q = |f: f64| lit.get(((lit.len() as f64 - 1.0) * f).max(0.0) as usize).copied().unwrap_or(0.0) * k;
            println!("{}\t{}\t{k:.2}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{}", e.path.split('\\').nth(2).unwrap_or("?"), e.path.rsplit('\\').next().unwrap_or(""), own as u8,
                lit.len() as f64 / all.len() as f64, q(0.5), q(0.9), q(0.99), all.iter().filter(|v| **v > 0.0005 && **v <= 0.05).count() as f64 / all.len() as f64, map.rsplit('\\').next().unwrap_or(""));
        }
    }
    Ok(())
}
