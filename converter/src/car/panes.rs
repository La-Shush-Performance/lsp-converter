//! Car glass found by what it is, not by its name, and the windscreen's
//! texture layout.
//!
//! - AC1 blends any material marked `blend 1`; EVO's body shader only cuts
//!   out, so a tinted window under a name the glass words do not cover
//!   ("EXT_WINDSHEILD", "Material #445", "notint", "wcwindow") came out as a
//!   solid sheet (rally cars "side windows not transparent at all", 28 Dec
//!   2026). Tinted glass is told by its evenness: one see-through level over
//!   the whole mesh, where grilles, decals and nets vary.
//! - EVO lays its sun haze, dirt and rain over INT_WINDSHIELD by the UVs. All
//!   73 stock windscreens (examples/windscreens.rs) share one layout: u 0..1
//!   from the left edge to the right, v 1 at the bottom edge, up the slope at
//!   the same scale. AC1 windscreens lie anywhere (u -2.4..3.3 on the E30,
//!   all on one point on the Blownout), which smeared the haze into streaks.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::frame::{self, Frame};
use super::geometry::{self, Geo, Inst, Under};
use super::materials::{self, Hints, Kind, Tex};
use crate::ac1::kn5::Kn5;

/// Even see-through glass: the mean alpha inside this range and the spread
/// (standard deviation over the surface) below `EVEN`.
const SEE_THROUGH: std::ops::Range<f64> = 0.05..0.9;
const EVEN: f64 = 0.12;
/// A tinted exterior material of this area and no colour of its own is
/// window glass; smaller or coloured ones are lenses, which keep their colour.
const WINDOW_M2: f64 = 0.15;
const COLOURLESS: f64 = 0.12;

/// What a mesh's surface shows: world area, mean alpha, its spread, chroma,
/// and how much light it gives when lit by its own picture.
#[derive(Default)]
pub struct Look {
    area: f64,
    alpha: f64,
    alpha_sq: f64,
    rgb: [f64; 3],
    glow: f64,
}

impl Look {
    pub fn add(&mut self, o: &Look) {
        self.area += o.area;
        self.alpha += o.alpha;
        self.alpha_sq += o.alpha_sq;
        self.glow += o.glow;
        for c in 0..3 {
            self.rgb[c] += o.rgb[c];
        }
    }
    fn mean(&self) -> f64 {
        self.alpha / self.area.max(1e-12)
    }
    fn even(&self) -> bool {
        let m = self.mean();
        SEE_THROUGH.contains(&m) && (self.alpha_sq / self.area.max(1e-12) - m * m).max(0.0).sqrt() < EVEN
    }
    fn chroma(&self) -> f64 {
        let c = self.rgb.map(|v| v / self.area.max(1e-12));
        c.iter().copied().fold(f64::MIN, f64::max) - c.iter().copied().fold(f64::MAX, f64::min)
    }
    /// The mean linear brightness of the picture where it is drawn.
    pub fn glow(&self) -> f64 {
        self.glow / self.area.max(1e-12)
    }
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// Area-weighted look of a mesh: each triangle sampled on a grid as fine as
/// its share of the picture (a dial or a window is often two triangles).
pub fn look(i: &Inst, img: &crate::io::texture::Image) -> Look {
    let mut l = Look::default();
    if img.w == 0 || img.h == 0 {
        return l;
    }
    for t in 0..i.mesh.index_count() / 3 {
        let v = [0, 1, 2].map(|j| i.mesh.index(t * 3 + j) as usize);
        let p = v.map(|x| { let q = i.mesh.position(x); frame::xform(&i.world, [q[0] as f64, q[1] as f64, q[2] as f64]) });
        let q = v.map(|x| { let u = i.mesh.uv(x); [u[0] as f64, u[1] as f64] });
        let (a, b) = ([0, 1, 2].map(|c| p[1][c] - p[0][c]), [0, 1, 2].map(|c| p[2][c] - p[0][c]));
        let ar = ((a[1] * b[2] - a[2] * b[1]).powi(2) + (a[2] * b[0] - a[0] * b[2]).powi(2) + (a[0] * b[1] - a[1] * b[0]).powi(2)).sqrt() * 0.5;
        if !ar.is_finite() || q.iter().flatten().any(|x| !x.is_finite()) {
            continue;
        }
        let texels = ((q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1])).abs() * 0.5 * img.w as f64 * img.h as f64;
        let n = (texels.sqrt() / 12.0).ceil().clamp(1.0, 24.0) as usize;
        // n x n equal pieces of the triangle, each at its centre
        let ar = ar / (n * n) as f64;
        for r in 0..n {
            for c in 0..2 * r + 1 {
                let (up, k) = (c % 2 == 0, (c / 2) as f64);
                let (w1, w2) = if up { (r as f64 - k + 1.0 / 3.0, k + 1.0 / 3.0) } else { (r as f64 - k - 1.0 / 3.0, k + 2.0 / 3.0) };
                let (w1, w2) = (w1 / n as f64, w2 / n as f64);
                let uv = [0, 1].map(|d| q[0][d] + w1 * (q[1][d] - q[0][d]) + w2 * (q[2][d] - q[0][d]));
                let x = ((uv[0].rem_euclid(1.0) * img.w as f64) as u32).min(img.w - 1);
                let y = ((uv[1].rem_euclid(1.0) * img.h as f64) as u32).min(img.h - 1);
                let at = ((y * img.w + x) * 4) as usize;
                let px = |k: usize| img.px[at + k] as f64 / 255.0;
                l.area += ar;
                l.alpha += ar * px(3);
                l.alpha_sq += ar * px(3) * px(3);
                for k in 0..3 {
                    l.rgb[k] += ar * px(k);
                }
                l.glow += ar * linear(px(0).max(px(1)).max(px(2))) * px(3);
            }
        }
    }
    l
}

/// Whether a cockpit mesh of these bounds (EVO frame) and area is a window
/// pane: taller than an instrument glass, and as wide as a windscreen or as
/// long as a side window out at the car's side.
fn pane_sized(lo: [f64; 3], hi: [f64; 3], area: f64) -> bool {
    let d = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let side = ((lo[0] + hi[0]) / 2.0).abs();
    area >= 0.08 && d[1] >= 0.15 && (d[0] >= 0.8 || (d[2] >= 0.3 && side >= 0.4))
}

/// Window glass the names do not tell, into `h.tinted` (exterior materials)
/// and `h.panes` (cockpit nodes). Returns the notes.
pub fn find(k: &Kn5, insts: &[Inst], f: &Frame, tex: &Tex, skin: Option<&Path>, h: &mut Hints) -> Vec<String> {
    let mut ext: HashMap<String, Look> = HashMap::new();
    let mut panes: HashSet<String> = HashSet::new();
    for i in insts.iter().filter(|i| i.under == Under::Body) {
        let Some(m) = k.materials.get(i.material) else { continue };
        let kind = materials::kind_of(m, &i.node, false, i.blur, i.cockpit, h);
        let named = kind == Kind::GaugeGlass;
        if !(kind == Kind::Generic && m.blend_mode == 1 || i.cockpit && named) {
            continue;
        }
        if i.cockpit {
            let (lo, hi) = super::body::evo_bounds(i, f);
            // the area and evenness only for a mesh the size of a window
            if !pane_sized(lo, hi, f64::MAX) {
                continue;
            }
        }
        let Some((img, _, _)) = m.texture("txDiffuse").and_then(|d| tex.image(d, skin)) else { continue };
        let l = look(i, &img);
        if i.cockpit {
            let (lo, hi) = super::body::evo_bounds(i, f);
            if pane_sized(lo, hi, l.area) && (named || l.even()) {
                panes.insert(i.node.to_lowercase());
            }
        } else {
            ext.entry(m.name.to_lowercase()).or_default().add(&l);
        }
    }
    let mut notes = Vec::new();
    let mut said: Vec<String> = Vec::new();
    for (name, l) in ext {
        if l.area > 0.0 && l.even() {
            let window = l.area >= WINDOW_M2 && l.chroma() < COLOURLESS;
            said.push(format!("{name} ({}, {:.2} m2, alpha {:.2})", if window { "window" } else { "lens" }, l.area, l.mean()));
            h.tinted.insert(name, window);
        }
    }
    said.sort();
    if !said.is_empty() {
        notes.push(format!("glass: see-through by its texture, not its name: {}", said.join(", ")));
    }
    if !panes.is_empty() {
        let mut p: Vec<&String> = panes.iter().collect();
        p.sort();
        notes.push(format!("glass: cockpit window panes by their size: {}", p.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    h.panes = panes;
    notes
}

/// Lay a windscreen's UVs out as every stock one's (module note). `false`
/// for a sheet too small to be one, which is left alone.
pub fn windscreen_uvs(g: &mut Geo) -> bool {
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for v in &g.verts {
        for c in 0..3 {
            lo[c] = lo[c].min(v.pos[c]);
            hi[c] = hi[c].max(v.pos[c]);
        }
    }
    let (w, y, d) = (hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
    if !(w >= 0.4 && y >= 0.05) {
        return false;
    }
    let up = (y.hypot(d) / w).min(1.0);
    for v in g.verts.iter_mut() {
        v.uv = [(hi[0] - v.pos[0]) / w, 1.0 - (v.pos[1] - lo[1]) / y * up];
        // u runs along -x: the tangent, square to the normal
        let n = v.nrm;
        let t = [-1.0 + n[0] * n[0], n[0] * n[1], n[0] * n[2]];
        let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
        if l > 1e-4 {
            v.tan = [t[0] / l, t[1] / l, t[2] / l, v.tan[3]];
        }
    }
    geometry::fix_handedness(g, 0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::car::geometry::Vert;

    /// A raked 1.2 m windscreen, 0.4 m high and 0.3 m deep, UVs all on one point.
    fn sheet() -> Geo {
        let v = |x: f32, y: f32, z: f32| Vert { pos: [x, y, z], nrm: [0.0, -0.6, -0.8], uv: [0.37, -0.3], uv1: [0.0; 2], tan: [0.0, 1.0, 0.0, 1.0], bone: 0, pad: 0 };
        Geo { verts: vec![v(0.6, 0.8, 1.0), v(-0.6, 0.8, 1.0), v(-0.6, 1.2, 0.7), v(0.6, 1.2, 0.7)], idx: vec![0, 1, 2, 0, 2, 3] }
    }

    #[test]
    fn a_windscreen_is_laid_out_as_stock() {
        let mut g = sheet();
        assert!(windscreen_uvs(&mut g));
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        // left edge u 0, right edge 1; the bottom v 1, the top the slope (0.5 m) over the width up
        let top = 1.0 - 0.5 / 1.2;
        assert!(near(g.verts[0].uv, [0.0, 1.0]) && near(g.verts[1].uv, [1.0, 1.0]));
        assert!(near(g.verts[2].uv, [1.0, top]) && near(g.verts[3].uv, [0.0, top]), "{:?}", g.verts[2].uv);
        for v in &g.verts {
            assert!((v.tan[0] + 1.0).abs() < 1e-5 && v.tan[3].abs() == 1.0);
        }
    }

    #[test]
    fn a_small_sheet_keeps_its_uvs() {
        let mut g = sheet();
        for v in g.verts.iter_mut() {
            v.pos[0] *= 0.2;
        }
        assert!(!windscreen_uvs(&mut g));
        assert_eq!(g.verts[0].uv, [0.37, -0.3]);
    }

    #[test]
    fn panes_are_told_from_instrument_glass() {
        // a windscreen, a side window, a dash glass, a centre-console glass
        assert!(pane_sized([-0.6, 0.8, 0.5], [0.6, 1.2, 1.1], 0.7));
        assert!(pane_sized([0.6, 0.8, -0.4], [0.7, 1.2, 0.5], 0.3));
        assert!(!pane_sized([0.2, 0.7, 0.5], [0.5, 0.82, 0.55], 0.04));
        assert!(!pane_sized([-0.1, 0.5, 0.0], [0.1, 0.7, 0.4], 0.1));
    }

    #[test]
    fn tint_is_even_and_a_grille_is_not() {
        let l = |a: &[f64]| Look { area: a.len() as f64, alpha: a.iter().sum(), alpha_sq: a.iter().map(|v| v * v).sum(), ..Default::default() };
        assert!(l(&[0.48, 0.5, 0.47]).even());
        assert!(!l(&[0.1, 0.9, 0.1, 0.9]).even());
        // clear and solid are neither
        assert!(!l(&[0.0, 0.01]).even() && !l(&[1.0, 1.0]).even());
    }
}
