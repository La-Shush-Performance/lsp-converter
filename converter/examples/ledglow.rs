//! What AC1's dash lights glow with: per car, each light of
//! `digital_instruments.ini` by its material's `ksEmissive` and the brightest
//! point (linear) of its picture where it is drawn. A `.png` instead of a car
//! folder prints that picture's brightest linear values. Stops after `secs`.
//!
//! cargo run --release --example ledglow -- <secs> <ac1 car dir | .png>...

use aceconv::ac1::car::Car;
use aceconv::car::{geometry, leds, panes};
use std::collections::BTreeMap;

fn lin(v: u8) -> f64 {
    let v = v as f64 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (secs, t0) = (a[0].parse::<u64>()?, std::time::Instant::now());
    for p in &a[1..] {
        if t0.elapsed().as_secs() > secs {
            println!("stopped at {p}");
            break;
        }
        if p.ends_with(".png") {
            let i = image::open(p)?.to_rgba8();
            let mut v: Vec<f64> = i.pixels().map(|c| lin(c[0].max(c[1]).max(c[2]))).collect();
            v.sort_by(f64::total_cmp);
            println!("{p}: max {:.3} 99.9% {:.3} 99% {:.3} 95% {:.3}", v[v.len() - 1], v[v.len() * 999 / 1000], v[v.len() * 99 / 100], v[v.len() * 95 / 100]);
            continue;
        }
        let Ok(car) = Car::open(std::path::Path::new(p)) else { continue };
        let nodes = leds::nodes(&car);
        if nodes.is_empty() {
            continue;
        }
        let Ok(k) = car.kn5() else { continue };
        let insts = geometry::flatten_with(&k, &nodes, &mut Vec::new());
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for i in insts.iter().filter(|i| i.cockpit && nodes.contains(&i.node.to_lowercase())) {
            let Some(m) = k.materials.get(i.material) else { continue };
            let e = m.prop("ksEmissive").map(|p| p.v3).unwrap_or_default();
            let pic = m.texture("txDiffuse").unwrap_or("-");
            let peak = k.textures.iter().find(|t| t.name.eq_ignore_ascii_case(pic))
                .and_then(|t| aceconv::io::texture::decode_any(t.data).ok()).map(|img| panes::peak(i, &img));
            *seen.entry(format!("{} em {:?} {} peak {}", m.name, e, pic, peak.map_or("?".into(), |p| format!("{p:.2}")))).or_default() += 1;
        }
        println!("== {}", std::path::Path::new(p).file_name().unwrap_or_default().to_string_lossy());
        for (s, n) in seen {
            println!("   {n:3} x {s}");
        }
    }
    Ok(())
}
