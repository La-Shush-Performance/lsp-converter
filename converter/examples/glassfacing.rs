//! Outside window glass that faces only into the cabin after conversion (the
//! game draws a face from its front only, so such a pane is not there from
//! outside): per car and mesh, the area facing out, facing in, and facing in
//! with no other sheet over it, and whether its node is mirrored.
//!
//! cargo run --release --example glassfacing -- <cars dir> [name filter]

use aceconv::ac1::car::Car;
use aceconv::car::{frame::{self, Frame}, geometry::{self, Geo}, materials::{self, Kind}, panes};

fn det(m: &frame::M4) -> f64 {
    m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8])
}

/// Every mirrored outside mesh over 0.1 m2, whatever its material: the area
/// facing out and in, as converted (winding turned round with the mirror).
fn mirrored(id: &str, k: &aceconv::ac1::kn5::Kn5, insts: &[geometry::Inst], f: &Frame, h: &materials::Hints) -> String {
    let mut out = String::new();
    for i in insts.iter().filter(|i| det(&i.world) < 0.0) {
        let Some(m) = k.materials.get(i.material) else { continue };
        let mut g = Geo::default();
        geometry::append(&mut g, i.mesh, &f.evo_m(&i.world), 0);
        // stored normals against the stored winding
        let (mut yes, mut n) = (0usize, 0usize);
        for t in (0..i.mesh.index_count() / 3).filter_map(|t| geometry::tri(i.mesh, t)) {
            let p = t.map(|v| i.mesh.position(v));
            let q = t.map(|v| i.mesh.normal(v));
            let s = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let (u, v) = (s(p[1], p[0]), s(p[2], p[0]));
            let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let d: f32 = (0..3).map(|k| c[k] * (q[0][k] + q[1][k] + q[2][k])).sum();
            n += 1;
            yes += (d > 0.0) as usize;
        }
        let (mut o, mut inn) = (0.0f32, 0.0f32);
        for t in g.idx.chunks_exact(3) {
            let p = [0, 1, 2].map(|j| g.verts[t[j] as usize].pos);
            let s = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let (u, v) = (s(p[1], p[0]), s(p[2], p[0]));
            let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let ar = c.iter().map(|x| x * x).sum::<f32>().sqrt() / 2.0;
            let d = s([0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0), [0.0, 0.6, 0.0]);
            if c[0] * d[0] + c[1] * d[1] + c[2] * d[2] > 0.0 { o += ar } else { inn += ar }
        }
        if o + inn > 0.1 {
            out += &format!("{id}\t{}\t{}\t{:?}\tout {o:.2} in {inn:.2} m2\t{:.2}\t{:?}{}\tagree {:.2}\n", i.node, m.name, materials::kind_of(m, &i.node, i.under == geometry::Under::Wheel, i.blur, i.cockpit, h), o / (o + inn), i.under, if i.cockpit { " cockpit" } else { "" }, yes as f32 / n.max(1) as f32);
        }
    }
    out
}

/// Outside glass that lies in the dash (the cover over the gauges): its box
/// against the driver's eye, its area and mean facing.
fn gauges(id: &str, car: &Car, k: &aceconv::ac1::kn5::Kn5, insts: &[geometry::Inst], f: &Frame, h: &materials::Hints) -> String {
    let e = car.ini("car.ini").nums("GRAPHICS", "DRIVEREYES");
    let eye = f.evo(if e.len() == 3 { [e[0], e[1], e[2]].map(|v| v as f64) } else { [0.35, 0.95, -0.2] });
    let mut out = String::new();
    for i in insts.iter().filter(|i| !i.cockpit && i.under == geometry::Under::Body) {
        let Some(m) = k.materials.get(i.material) else { continue };
        let kind = materials::kind_of(m, &i.node, false, i.blur, false, h);
        if !matches!(kind, Kind::Glass | Kind::LampGlass) || m.shader.to_lowercase().contains("windscreen") {
            continue;
        }
        let (lo, hi) = aceconv::car::body::evo_bounds(i, f);
        if lo[2] > eye[2] + 0.1 && hi[2] < eye[2] + 1.3 && hi[1] < eye[1] + 0.05 && lo[1] > eye[1] - 0.6 && hi[0].abs().max(lo[0].abs()) < 0.75 {
            let mut g = Geo::default();
            geometry::append_glass(&mut g, i.mesh, &f.evo_m(&i.world), 0);
            let (mut n, mut area) = ([0.0f32; 3], 0.0f32);
            for t in g.idx.chunks_exact(3) {
                let p = [0, 1, 2].map(|j| g.verts[t[j] as usize].pos);
                let s = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                let (u, v) = (s(p[1], p[0]), s(p[2], p[0]));
                let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                area += c.iter().map(|x| x * x).sum::<f32>().sqrt() / 2.0;
                (0..3).for_each(|k| n[k] += c[k] / 2.0);
            }
            out += &format!("{id}\t{}\t{}\t{kind:?}\tx {:.2}..{:.2} y {:+.2}..{:+.2} z {:+.2}..{:+.2} from the eye\t{area:.3} m2 faces {:+.2} {:+.2} {:+.2}\n", i.node, m.name, lo[0], hi[0], lo[1] - eye[1], hi[1] - eye[1], lo[2] - eye[2], hi[2] - eye[2], n[0] / area, n[1] / area, n[2] / area);
        }
    }
    out
}

fn one(p: &std::path::Path) -> anyhow::Result<String> {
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
    if std::env::var("GAUGES").is_ok() {
        return Ok(gauges(&id, &car, &k, &insts, &f, &h));
    }
    if std::env::var("MIRRORED").is_ok() {
        return Ok(mirrored(&id, &k, &insts, &f, &h));
    }
    let mut all = Geo::default();
    let mut from = Vec::new();
    for i in insts.iter().filter(|i| !i.cockpit && i.under == geometry::Under::Body) {
        let Some(m) = k.materials.get(i.material) else { continue };
        if materials::kind_of(m, &i.node, false, i.blur, false, &h) != Kind::Glass || m.shader.to_lowercase().contains("windscreen") {
            continue;
        }
        from.push((all.tris(), i, m));
        geometry::append_glass(&mut all, i.mesh, &f.evo_m(&i.world), 0);
    }
    let inside = [0.0f32, 0.9, -0.2];
    let (keep, ..) = panes::sheets(&all, &Geo::default(), inside);
    let mut out = String::new();
    for (n, (a, i, m)) in from.iter().enumerate() {
        let b = from.get(n + 1).map(|x| x.0).unwrap_or(all.tris());
        let (mut o, mut inn, mut alone) = (0.0f32, 0.0f32, 0.0f32);
        for t in *a..b {
            let p = [0, 1, 2].map(|j| all.verts[all.idx[t * 3 + j] as usize].pos);
            let s = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let (u, v) = (s(p[1], p[0]), s(p[2], p[0]));
            let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let ar = c.iter().map(|x| x * x).sum::<f32>().sqrt() / 2.0;
            let mid = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
            // glass round the cabin only, not a lamp's
            if mid[1] < 0.6 || mid[2].abs() > 2.2 {
                continue;
            }
            let d = s(mid, inside);
            if c[0] * d[0] + c[1] * d[1] + c[2] * d[2] > 0.0 {
                o += ar;
            } else {
                inn += ar;
                if keep[t] {
                    alone += ar;
                }
            }
        }
        if alone > 0.05 {
            out += &format!("{id}\t{}\t{}\t{}\tout {o:.2} in {inn:.2} alone {alone:.2} m2\t{}\n", i.node, m.name, m.shader, if det(&i.world) < 0.0 { "mirrored" } else { "" });
        }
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
