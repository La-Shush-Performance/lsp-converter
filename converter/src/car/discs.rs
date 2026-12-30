//! Where a brake disc glows when AC1 does not say.
//!
//! EVO's disc shader lights the white part of a mask in the brake's
//! temperature colour, by the disc's UVs. The stock mask is made for the
//! stock picture, two discs side by side, so on an AC1 disc (one to the
//! picture, or any other layout) it glows in two ovals. An AC1 disc with a
//! `txGlow` brings its own; for the 40 of 98 materials without one
//! (`examples/glassdiscs.rs`) the ring the pads touch is painted here, from
//! where each triangle sits on the wheel.

use std::collections::HashMap;

use super::geometry::{self, Bone, Geo};
use crate::io::texture::Image;

const SIDE: usize = 256;

/// The glow from the hub (0) to the disc's edge (1): the stock mask's ring
/// (`Disc_Glow_Mask`: from about 0.6 of the radius out).
fn ring(q: f64) -> f64 {
    let s = |a: f64, b: f64| { let t = ((q - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) };
    s(0.58, 0.70) * (1.0 - 0.25 * s(0.93, 1.0))
}

/// The hub of each wheel's disc and how far out the disc reaches.
pub struct Reach {
    /// bone -> (hub y, hub z, radius)
    hubs: HashMap<u16, (f64, f64, f64)>,
}

impl Reach {
    /// From every disc section of the car: a hub on a material of its own is
    /// measured against the whole disc.
    pub fn of(discs: impl Iterator<Item = Geo>, bones: &[Bone]) -> Reach {
        let worlds = geometry::worlds_of(bones);
        let mut hubs: HashMap<u16, (f64, f64, f64)> = bones.iter().enumerate().filter(|(_, b)| b.name.starts_with("DISC_"))
            .filter_map(|(i, b)| worlds.get(&b.name).map(|w| (i as u16, (w[13], w[14], 0.0)))).collect();
        for g in discs {
            for v in &g.verts {
                if let Some(h) = hubs.get_mut(&v.bone) {
                    h.2 = h.2.max((v.pos[1] as f64 - h.0).hypot(v.pos[2] as f64 - h.1));
                }
            }
        }
        Reach { hubs }
    }

    /// The glow mask of one disc section, over its own UVs. Where two parts
    /// share a texel it is their mean.
    pub fn glow(&self, g: &Geo) -> Image {
        let mut sum = vec![(0.0f64, 0.0f64); SIDE * SIDE];
        for t in g.idx.chunks_exact(3) {
            let v = [0, 1, 2].map(|k| &g.verts[t[k] as usize]);
            let Some(h) = self.hubs.get(&v[0].bone).filter(|h| h.2 > 0.0) else { continue };
            let uv = v.map(|v| [v.uv[0] as f64 * SIDE as f64, v.uv[1] as f64 * SIDE as f64]);
            let at = |w: [f64; 3]| {
                let p = [1, 2].map(|c| (0..3).map(|k| v[k].pos[c] as f64 * w[k]).sum::<f64>());
                ring((p[0] - h.0).hypot(p[1] - h.1) / h.2)
            };
            let mut put = |x: i64, y: i64, w: [f64; 3]| {
                let s = &mut sum[y.rem_euclid(SIDE as i64) as usize * SIDE + x.rem_euclid(SIDE as i64) as usize];
                *s = (s.0 + at(w), s.1 + 1.0);
            };
            let lo = [0, 1].map(|c| uv.iter().map(|p| p[c]).fold(f64::MAX, f64::min));
            let hi = [0, 1].map(|c| uv.iter().map(|p| p[c]).fold(f64::MIN, f64::max));
            let area = (uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1]);
            if !area.is_finite() || (0..2).any(|c| hi[c] - lo[c] > 4.0 * SIDE as f64) {
                continue;
            }
            let mut any = false;
            if area.abs() > 1e-6 {
                for y in lo[1].floor() as i64..=hi[1].floor() as i64 {
                    for x in lo[0].floor() as i64..=hi[0].floor() as i64 {
                        let p = [x as f64 + 0.5, y as f64 + 0.5];
                        let e = |a: usize, b: usize| ((uv[b][0] - uv[a][0]) * (p[1] - uv[a][1]) - (uv[b][1] - uv[a][1]) * (p[0] - uv[a][0])) / area;
                        let w = [e(1, 2), e(2, 0), e(0, 1)];
                        if w.iter().all(|w| *w >= -1e-6) {
                            put(x, y, w);
                            any = true;
                        }
                    }
                }
            }
            if !any {
                // smaller than a texel (or on one point): its middle
                let m = [0, 1].map(|c| (uv.iter().map(|p| p[c]).sum::<f64>() / 3.0).floor() as i64);
                put(m[0], m[1], [1.0 / 3.0; 3]);
            }
        }
        let px = sum.iter().flat_map(|(s, n)| { let v = if *n > 0.0 { (s / n * 255.0).round() as u8 } else { 0 }; [v, v, v, 255] }).collect();
        Image { w: SIDE as u32, h: SIDE as u32, px }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::car::frame;
    use crate::car::geometry::Vert;

    /// A square of `r` round the hub at (0.7, 0.3, 1.2), its picture square on it.
    fn disc(r: f32) -> Geo {
        let v = |y: f32, z: f32| Vert { pos: [0.7, 0.3 + y * r, 1.2 + z * r], nrm: [1.0, 0.0, 0.0], uv: [0.5 + z * 0.5, 0.5 - y * 0.5], uv1: [0.0; 2], tan: [0.0, 0.0, 1.0, 1.0], bone: 1, pad: 0 };
        Geo { verts: vec![v(-1.0, -1.0), v(-1.0, 1.0), v(1.0, 1.0), v(1.0, -1.0)], idx: vec![0, 1, 2, 0, 2, 3] }
    }

    fn bones() -> Vec<Bone> {
        let mut m = frame::I4;
        (m[12], m[13], m[14]) = (0.7, 0.3, 1.2);
        vec![Bone { name: "CAR_BODY".into(), parent: String::new(), local: frame::I4 }, Bone { name: "DISC_LF".into(), parent: "CAR_BODY".into(), local: m }]
    }

    #[test]
    fn the_glow_is_a_ring_round_the_hub() {
        // the square's corners reach 0.15 x 1.414 out
        let r = Reach::of([disc(0.15)].into_iter(), &bones());
        let img = r.glow(&disc(0.15));
        let at = |u: f64, v: f64| img.px[((v * SIDE as f64) as usize * SIDE + (u * SIDE as f64) as usize) * 4];
        assert_eq!(at(0.5, 0.5), 0, "the hub");
        assert!(at(0.5, 0.02) > 230 || at(0.02, 0.02) > 150, "the pads' ring");
        assert!(at(0.9, 0.9) > 200, "all the way round");
        // a hub cap measured against the disc it sits on: no glow
        let cap = disc(0.05);
        assert!(r.glow(&cap).px.chunks(4).all(|c| c[0] == 0));
    }
}
