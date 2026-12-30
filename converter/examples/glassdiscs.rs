//! What AC1 shows of a car's window glass and brake discs: per material the
//! area, how much it covers (mean alpha over the meshes), its colour, and
//! for discs which pictures they carry. For setting the rules by which the
//! converter hands both to EVO.
//!
//! cargo run --release --example glassdiscs -- <cars dir> [every n-th car] [name filter]

use aceconv::ac1::car::Car;
use aceconv::car::{body, frame::Frame, geometry, materials::{self, Kind}, panes};
use std::collections::BTreeMap;
use std::path::Path;

fn one(p: &Path) -> anyhow::Result<String> {
    let id = p.file_name().unwrap().to_string_lossy().to_string();
    let car = Car::open(p)?;
    let k = car.kn5()?;
    let f = Frame::build(&car, &k);
    let insts = geometry::flatten(&k, &mut Vec::new());
    let mut h = materials::Hints::from_data(car.ini("lights.ini"), car.ini("mirrors.ini"), Default::default());
    let tex = materials::Tex::new(&k, &id);
    let skin = car.skins.first().map(|s| car.skin_dir(s));
    h.eye = <[f64; 3]>::try_from(car.ini("car.ini").nums("GRAPHICS", "DRIVEREYES")).ok().map(|e| f.evo(e));
    panes::find(&k, &insts, &f, &tex, skin.as_deref(), &mut h);
    let mut all: BTreeMap<(&str, usize), panes::Look> = BTreeMap::new();
    let mut imgs = BTreeMap::new();
    for i in &insts {
        let Some(m) = k.materials.get(i.material) else { continue };
        let kind = materials::kind_of(m, &i.node, i.under == geometry::Under::Wheel, i.blur, i.cockpit, &h);
        let what = match kind {
            Kind::Glass if i.cockpit || m.shader.to_lowercase().contains("windscreen") => "in",
            Kind::Glass => "out",
            Kind::Disc => "disc",
            _ => continue,
        };
        let img = imgs.entry(i.material).or_insert_with(|| m.texture("txDiffuse").and_then(|d| tex.image(d, skin.as_deref())).map(|x| x.0));
        if let Some(img) = img {
            all.entry((what, i.material)).or_default().add(&panes::look(i, img));
        }
    }
    let mut out = String::new();
    for ((what, mi), l) in all {
        let m = &k.materials[mi];
        let c = l.rgb();
        let pics: Vec<&str> = ["txNormal", "txMaps", "txBlur", "txGlow", "txDetail"].into_iter().filter(|t| m.texture(t).is_some_and(|x| !x.is_empty() && tex.image(x, skin.as_deref()).is_some())).collect();
        out += &format!("{what}\t{id}\t{}\t{}\tblend {}\t{:.2} m2\talpha {:.3} level {:.2} steady {:.2}\trgb {:.3} {:.3} {:.3}\t{}\n", m.name, m.shader, m.blend_mode, l.area(), l.mean(), l.level(), l.steady(), c[0], c[1], c[2], pics.join(" "));
    }
    // how the converter splits the windows
    let mut plan = body::plan(&k, &insts, &f, &h, &[], None);
    for n in panes::split_dark(&mut plan.sections, &k, &insts, &tex, skin.as_deref()) {
        out += &format!("split\t{id}\t{n}\n");
    }
    Ok(out)
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let every: usize = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
    let filt = a.get(2).map(|s| s.to_lowercase()).unwrap_or_default();
    let mut dirs: Vec<_> = std::fs::read_dir(&a[0])?.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.to_string_lossy().to_lowercase().contains(&filt)).collect();
    dirs.sort();
    let dirs: Vec<_> = dirs.into_iter().step_by(every).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| while let Some(p) = dirs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                match one(p) {
                    Ok(t) => print!("{t}"),
                    Err(e) => println!("skip\t{}\t{e}", p.display()),
                }
            });
        }
    });
    Ok(())
}
