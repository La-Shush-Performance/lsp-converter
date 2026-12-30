//! Materials whose AC1 shader takes the see-through amount from the normal
//! map's alpha (`materials::opacity_slot`): per car and material, the mean
//! alpha of its colour picture and of its normal map, under the first skin.
//!
//! `WHEELS=1`: the wheels' solid materials whose picture has an alpha instead
//! (AC1 draws them solid: `wheels::assign`), with their share of the corner.
//!
//! cargo run --release --example alphasource -- <cars dir> [name filter]

use aceconv::ac1::car::Car;
use aceconv::car::{geometry, materials};

fn one(p: &std::path::Path) -> anyhow::Result<String> {
    let id = p.file_name().unwrap().to_string_lossy().to_string();
    let car = Car::open(p)?;
    let k = car.kn5()?;
    let insts = geometry::flatten(&k, &mut Vec::new());
    let tex = materials::Tex::new(&k, &id);
    let skin = car.skins.first().map(|s| car.skin_dir(s));
    let mut out = String::new();
    if std::env::var("WHEELS").is_ok() {
        for blur in [false, true] {
            let mut by: std::collections::BTreeMap<usize, usize> = Default::default();
            for i in insts.iter().filter(|i| i.under == geometry::Under::Wheel && i.blur == blur) {
                *by.entry(i.material).or_default() += i.mesh.index_count() / 3;
            }
            let all: usize = by.values().sum();
            for (n, tris) in by {
                let Some(m) = k.materials.get(n).filter(|m| m.blend_mode != 1 && !m.alpha_tested && !m.shader.to_lowercase().contains("tyre")) else { continue };
                let Some((_, img)) = tex.opacity(m, skin.as_deref()) else { continue };
                let a = materials::mean(&img)[3];
                if a < 0.9 {
                    out += &format!("{id}\t{}\t{}\t{}\talpha {a:.2}\t{:.0} % of its triangles\n", if blur { "blur" } else { "rim" }, m.name, m.shader, 100.0 * tris as f64 / all as f64);
                }
            }
        }
        return Ok(out);
    }
    for (n, m) in k.materials.iter().enumerate().filter(|(_, m)| (m.blend_mode == 1 || m.alpha_tested) && materials::opacity_slot(m) == "txNormal") {
        let mean = |slot: &str| {
            let img = m.texture(slot).filter(|t| !t.is_empty()).and_then(|t| tex.image(t, skin.as_deref()))?.0;
            let s: u64 = img.px.chunks_exact(4).map(|c| c[3] as u64).sum();
            Some(s as f64 / (img.px.len() / 4) as f64 / 255.0)
        };
        let show = |v: Option<f64>| v.map_or("none".into(), |v| format!("{v:.2}"));
        let on: Vec<&geometry::Inst> = insts.iter().filter(|i| i.material == n).collect();
        let blur = on.iter().any(|i| i.blur);
        out += &format!("{id}\t{}\t{}\tblend {} test {}\tcolour {}\tnormal {}\t{} mesh(es){}\n", m.name, m.shader, m.blend_mode, m.alpha_tested, show(mean("txDiffuse")), show(mean("txNormal")), on.len(), if blur { "\tblur" } else { "" });
    }
    Ok(out)
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let filt = a.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
    let mut dirs: Vec<_> = std::fs::read_dir(&a[0])?.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.to_string_lossy().to_lowercase().contains(&filt)).collect();
    dirs.sort();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| while let Some(p) = dirs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                match one(p) {
                    Ok(t) => print!("{t}"),
                    Err(e) => eprintln!("{}: {e}", p.display()),
                }
            });
        }
    });
    Ok(())
}
