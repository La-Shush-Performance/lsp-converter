//! Scan AC1 cars for what breaks in EVO without converting them:
//!
//! - SUSP: an axle whose suspension lacks a point its TYPE needs (EVO:
//!   "Cannot create suspension type: 0", the game crashes as the car loads),
//!   or a TYPE AC1 itself does not have;
//! - FOUND: glass `panes::find` tells by its texture or size;
//! - VEIL: a see-through mesh (blend 1) the converter does not file as glass
//!   although most of its area is half transparent: a hard cut-out draws it
//!   solid (a side window no one can see through);
//! - GLASS: how many glass layers face the driver's view (windscreen meshes
//!   outside / inside), where more than one of a side stacks up;
//! - DATA / KN5: a car that does not open at all.
//!
//! cargo run --release --example carscan -- <cars dir | car dir>...

use aceconv::ac1::car::Car;
use aceconv::car::{frame::Frame, geometry, materials::{self, Hints, Kind, Tex}, panes};
use std::path::PathBuf;

const NEED: [(&str, &[&str]); 2] = [
    ("DWB", &["WBCAR_TOP_FRONT", "WBCAR_TOP_REAR", "WBCAR_BOTTOM_FRONT", "WBCAR_BOTTOM_REAR", "WBTYRE_TOP", "WBTYRE_BOTTOM", "WBCAR_STEER", "WBTYRE_STEER"]),
    ("STRUT", &["STRUT_CAR", "STRUT_TYRE", "WBCAR_BOTTOM_FRONT", "WBCAR_BOTTOM_REAR", "WBTYRE_BOTTOM", "WBCAR_STEER", "WBTYRE_STEER"]),
];

fn three(v: Option<&str>) -> bool {
    v.map(|v| v.split(',').filter(|x| x.trim().parse::<f64>().is_ok()).count() >= 3).unwrap_or(false)
}

fn susp(car: &Car) -> Vec<String> {
    let s = car.ini("suspensions.ini");
    let mut out = Vec::new();
    for sec in ["FRONT", "REAR"] {
        let kind = s.get(sec, "TYPE").unwrap_or("(none)").trim().to_uppercase();
        match kind.as_str() {
            "AXLE" => {
                let n = s.num("AXLE", "LINK_COUNT").unwrap_or(4.0) as usize;
                let ok = (0..n).filter(|k| three(s.get("AXLE", &format!("J{k}_CAR"))) && three(s.get("AXLE", &format!("J{k}_AXLE")))).count();
                if ok < n {
                    out.push(format!("SUSP {sec} AXLE {ok} of {n} links"));
                }
            }
            "ML" => {
                let ok = (0..5).filter(|k| three(s.get(sec, &format!("JOINT{k}_CAR"))) && three(s.get(sec, &format!("JOINT{k}_TYRE")))).count();
                out.push(format!("SUSP {sec} ML {ok} of 5 joints"));
            }
            k => match NEED.iter().find(|x| x.0 == k) {
                Some((_, keys)) => {
                    let miss: Vec<&str> = keys.iter().filter(|p| !three(s.get(sec, p))).copied().collect();
                    if !miss.is_empty() {
                        out.push(format!("SUSP {sec} {k} lacks {}", miss.join(" ")));
                    }
                }
                None => out.push(format!("SUSP {sec} TYPE={k}")),
            },
        }
    }
    out
}

fn glass(car: &Car) -> anyhow::Result<Vec<String>> {
    let k = car.kn5()?;
    let mut notes = Vec::new();
    let insts = geometry::flatten(&k, &mut notes);
    let mut h = Hints::from_data(car.ini("lights.ini"), car.ini("mirrors.ini"), Default::default());
    let tex = Tex::new(&k, "scan");
    let mut out = Vec::new();
    let frame = Frame::build(car, &k);
    let skin = car.skins.first().map(|s| car.skin_dir(s));
    h.eye = <[f64; 3]>::try_from(car.ini("car.ini").nums("GRAPHICS", "DRIVEREYES")).ok().map(|e| frame.evo(e));
    out.extend(panes::find(&k, &insts, &frame, &tex, skin.as_deref(), &mut h).into_iter().map(|n| format!("FOUND {n}")));
    let (mut ext, mut int) = (Vec::new(), Vec::new());
    for i in &insts {
        let Some(m) = k.materials.get(i.material) else { continue };
        let kind = materials::kind_of(m, &i.node, i.under == geometry::Under::Wheel, i.blur, i.cockpit, &h);
        let sh = m.shader.to_lowercase();
        if kind == Kind::Glass {
            if i.cockpit || sh.contains("windscreen") { &mut int } else { &mut ext }.push(format!("{}|{}|{}", i.node, m.name, m.shader));
            continue;
        }
        if m.blend_mode != 1 || i.under != geometry::Under::Body || matches!(kind, Kind::GaugeGlass | Kind::LampGlass | Kind::Mirror | Kind::Lamp | Kind::Led) {
            continue;
        }
        let Some((img, _, _)) = m.texture("txDiffuse").and_then(|d| tex.image(d, None)) else { continue };
        let (mut all, mut mid, mut sum) = (0f64, 0f64, 0f64);
        for t in 0..i.mesh.index_count() / 3 {
            let v: Vec<usize> = (0..3).map(|j| i.mesh.index(t * 3 + j) as usize).collect();
            let p: Vec<[f32; 3]> = v.iter().map(|x| i.mesh.position(*x)).collect();
            let q: Vec<[f32; 2]> = v.iter().map(|x| i.mesh.uv(*x)).collect();
            let (a, b) = ([0, 1, 2].map(|c| (p[1][c] - p[0][c]) as f64), [0, 1, 2].map(|c| (p[2][c] - p[0][c]) as f64));
            let area = ((a[1] * b[2] - a[2] * b[1]).powi(2) + (a[2] * b[0] - a[0] * b[2]).powi(2) + (a[0] * b[1] - a[1] * b[0]).powi(2)).sqrt() * 0.5;
            let (u, w) = ((q[0][0] + q[1][0] + q[2][0]) / 3.0, (q[0][1] + q[1][1] + q[2][1]) / 3.0);
            let x = ((u.rem_euclid(1.0) * img.w as f32) as u32).min(img.w - 1);
            let y = ((w.rem_euclid(1.0) * img.h as f32) as u32).min(img.h - 1);
            let al = img.px[((y * img.w + x) * 4 + 3) as usize] as f64 / 255.0;
            all += area;
            sum += area * al;
            if (0.05..0.9).contains(&al) {
                mid += area;
            }
        }
        if all > 0.05 && mid > 0.6 * all {
            out.push(format!("VEIL {} | {} | {} | {:?} | cockpit {} | {:.2} m2, alpha {:.2}", i.node, m.name, m.shader, kind, i.cockpit as u8, all, sum / all));
        }
    }
    if ext.len() + int.len() > 0 {
        out.push(format!("GLASS out {} in {} : {} // {}", ext.len(), int.len(), ext.join(", "), int.join(", ")));
    }
    Ok(out)
}

fn main() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for a in std::env::args().skip(1).map(PathBuf::from) {
        if a.join("data.acd").is_file() || a.join("data").is_dir() {
            dirs.push(a);
        } else if let Ok(rd) = std::fs::read_dir(&a) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.join("data.acd").is_file() || p.join("data").is_dir()));
        }
    }
    dirs.sort();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| while let Some(d) = dirs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let car = match Car::open(&d) {
            Ok(c) => c,
            Err(e) => {
                println!("{name}\tDATA {e}");
                continue;
            }
        };
        let mut l = susp(&car);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| glass(&car))) {
            Ok(Ok(g)) => l.extend(g),
            Ok(Err(e)) => l.push(format!("KN5 {e}")),
            Err(_) => l.push("KN5 panicked".into()),
        }
        for x in l {
            println!("{name}\t{x}");
        }
            });
        }
    });
}
