//! Shift lights and dash LEDs (requirements car-lights-leds-display.md).
//!
//! # What the game wants (stock cars)
//!
//! - An LED is a VehicleLed material whose `LedMask` red channel picks the
//!   LED: stock masks hold 0, 10, 20, ... (of 255) for Led_01, Led_02, ...
//!   and 255 for "no LED" (common_assets led_1 `int_leds_f`, mx5_na
//!   `int_decals_f`); the LED emits its emissive map times the LED's value
//!   and colour from the `.carledsystem`.
//! - `.carledsystem` (CarLedSystemData): rule groups (rpm f1, engine limiter
//!   f3, fuel f4, light stages f19, ...) of instances {led, physics value,
//!   on / off time, colour, value}; `engine_limiter_rpm` f33; every one of
//!   the 69 stock files ends with `intensity_filters` f35 and a fixed32 f33
//!   (a constant 2.0), kept as they are.
//!
//! # From AC1 (`digital_instruments.ini`)
//!
//! - `[LED_n]` OBJECT_NAME / RPM_SWITCH / EMISSIVE / BLINK_SWITCH / BLINK_HZ;
//! - `[RPM_SERIE_n]` PREFIX + START_INDEX..END_INDEX meshes spread over
//!   RPM_START..RPM_END, shown as they are painted (no colour is declared);
//!   a car with more than the game's 26 LEDs shares them out (`slots`);
//! - `[FUEL_WARNING_n]` OBJECT_NAME / FUEL_SWITCH (litres; on below it).
//!
//! The limiter field is the car's own (engine.ini LIMITER), no shift light
//! is set past it, and a car without AC1 LEDs keeps none of the donor's
//! rules (every group emptied).

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;

use crate::ac1::car::Car;
use crate::ac1::kn5::Material;
use crate::car::body::Plan;
use crate::car::frame;
use crate::car::fx;
use crate::car::geometry::Inst;
use crate::car::materials::{self, Hints, Kind};
use crate::files::Files;
use crate::io::material::{get_prop, get_slot, set_prop, set_slot};
use crate::io::pb::{Field, Msg, Val};

#[derive(Clone, Debug)]
pub struct Led {
    /// 0-based LedLight index
    pub index: usize,
    pub node: String,
    pub what: LedKind,
    pub colour: [f32; 3],
    /// AC1 hides it while it is off and shows it as painted (an
    /// `[RPM_SERIE_n]`, a `[FUEL_WARNING_n]`), `colour` being our guess
    /// where the mod declares none
    pub painted: bool,
    /// the colour is ours, not the mod's
    pub guess: bool,
    /// its material glows like a lamp in AC1, whatever picture it wears
    pub lamp: bool,
}

/// The AC1 glow (`ksEmissive`) from which a dash light is a lamp and not
/// part of a screen: 75..777 on the shift lights of the cars that set one,
/// 0..15 on the bars and icons of displays (`examples/ledglow.rs`).
const LAMP: f32 = 20.0;

/// The LedLights the game has.
const MOST: usize = 26;

/// The LedLight of each wanted LED (`series[i]`: the series it is of), None
/// when there is none left. Over 26, a series shares the lights its length
/// earns, neighbours on one light: the RSS Mercer's rev bar is 80 segments,
/// of which 26 became LEDs and 54 stayed lit for good, a red and white bar
/// glaring over the display (30 Dec 2026).
fn slots(series: &[Option<usize>]) -> Vec<Option<usize>> {
    if series.len() <= MOST {
        return (0..series.len()).map(Some).collect();
    }
    let mut len: BTreeMap<usize, usize> = BTreeMap::new();
    for s in series.iter().flatten() {
        *len.entry(*s).or_default() += 1;
    }
    let long: usize = len.values().sum();
    let single = (series.len() - long).min(MOST.saturating_sub(len.len()));
    // the short ones first, up to an even share each: 5 shift lights beside
    // an 80-segment bar keep 5 lights
    let mut by_len: Vec<(usize, usize)> = len.iter().map(|(s, n)| (*n, *s)).collect();
    by_len.sort_unstable();
    let (mut free, mut left) = (MOST - single, by_len.len());
    let mut most: BTreeMap<usize, usize> = BTreeMap::new();
    for (n, s) in by_len {
        let k = (free / left).clamp(1, n);
        most.insert(s, k);
        free = free.saturating_sub(k);
        left -= 1;
    }
    let mut next = single;
    // series -> (its first light, how many)
    let share: BTreeMap<usize, (usize, usize)> = most.into_iter().map(|(s, k)| {
        next += k;
        (s, (next - k, k))
    }).collect();
    let (mut alone, mut at) = (0, BTreeMap::<usize, usize>::new());
    series.iter().map(|s| match s {
        None => {
            alone += 1;
            (alone <= single).then_some(alone - 1)
        }
        Some(s) => {
            let i = at.entry(*s).or_default();
            *i += 1;
            let (first, k) = share[s];
            Some(first + (*i - 1) * k / len[s]).filter(|x| *x < MOST)
        }
    }).collect()
}

#[derive(Clone, Debug)]
pub enum LedKind {
    /// on above rpm; blinks from an rpm on, so many times a second
    Rpm(f32, Option<(f32, f32)>),
    /// on below litres
    Fuel(f32),
}

#[derive(Default)]
pub struct LedPlan {
    pub leds: Vec<Led>,
    pub limiter: f32,
    /// the donor's VehicleLed material, read before the body overwrites it
    pub template: Option<Msg>,
    pub notes: Vec<String>,
}

/// AC1 shift-light colours by position along a series (ours: green,
/// yellow, red thirds, like most AC1 and EVO shift lights).
fn serie_colour(i: usize, n: usize) -> [f32; 3] {
    let t = i as f32 / n.max(1) as f32;
    if t < 0.4 { [0.0, 1.0, 0.0] } else if t < 0.75 { [1.0, 0.8, 0.0] } else { [1.0, 0.0, 0.0] }
}

/// One LED the mod declares: its node, when it is on, its colour (None: the
/// mod gives none, we guess one), the `[RPM_SERIE_n]` it is of.
struct Want {
    node: String,
    what: LedKind,
    colour: Result<[f32; 3], [f32; 3]>,
    series: Option<usize>,
}

/// Every LED of `digital_instruments.ini`.
fn wanted(car: &Car) -> Vec<Want> {
    let mut want = Vec::new();
    let num = |kv: &indexmap::IndexMap<String, String>, k: &str| kv.get(k).and_then(|v| crate::ac1::ini::num_of(v)).map(|v| v as f32);
    let blink = |kv: &indexmap::IndexMap<String, String>| num(kv, "BLINK_SWITCH").filter(|b| *b > 0.0).map(|b| (b, num(kv, "BLINK_HZ").unwrap_or(8.0)));
    for (si, (sec, kv)) in car.ini("digital_instruments.ini").sections.iter().enumerate() {
        if sec.starts_with("LED_") {
            let Some(n) = kv.get("OBJECT_NAME") else { continue };
            let rpm = num(kv, "RPM_SWITCH").unwrap_or(0.0);
            if rpm <= 0.0 {
                continue;
            }
            let col = fx::hue(fx::rgb(kv.get("EMISSIVE")));
            want.push(Want { node: n.to_lowercase(), what: LedKind::Rpm(rpm, blink(kv)), colour: Ok(if col == [0.0; 3] { [1.0, 0.0, 0.0] } else { col }), series: None });
        } else if sec.starts_with("RPM_SERIE_") {
            let prefix = kv.get("PREFIX").cloned().unwrap_or_default();
            let a = kv.get("START_INDEX").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
            let b = kv.get("END_INDEX").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(-1);
            let r0 = num(kv, "RPM_START").unwrap_or(0.0);
            let r1 = num(kv, "RPM_END").unwrap_or(r0);
            let n = (b - a + 1).max(0) as usize;
            for k in 0..n {
                let rpm = if n > 1 { r0 + (r1 - r0) * k as f32 / (n - 1) as f32 } else { r0 };
                want.push(Want { node: format!("{}{}", prefix, a + k as i64).to_lowercase(), what: LedKind::Rpm(rpm, blink(kv)), colour: Err(serie_colour(k, n)), series: Some(si) });
            }
        } else if sec.starts_with("FUEL_WARNING_") {
            let Some(n) = kv.get("OBJECT_NAME") else { continue };
            let col = fx::hue(fx::rgb(kv.get("EMISSIVE")));
            want.push(Want {
                node: n.to_lowercase(), what: LedKind::Fuel(num(kv, "FUEL_SWITCH").unwrap_or(5.0)),
                colour: if col == [0.0; 3] { Err([1.0, 0.6, 0.0]) } else { Ok(col) }, series: None,
            });
        }
    }
    want
}

/// The meshes AC1 shows and hides as LEDs, lower case: a mod may keep them
/// hidden in its kn5 (`geometry::flatten_with`).
pub fn nodes(car: &Car) -> std::collections::HashSet<String> {
    wanted(car).into_iter().map(|w| w.node).collect()
}

pub fn prepare(car: &Car, insts: &[Inst], mats: &[Material], files: &Files, id: &str, hints: &mut Hints) -> LedPlan {
    let mut p = LedPlan::default();
    p.limiter = car.ini("engine.ini").num("ENGINE_DATA", "LIMITER").unwrap_or(7000.0) as f32;
    p.template = files.get(&format!("content\\cars\\{id}\\materials\\INT_LED.material")).and_then(|b| Msg::parse(b).ok());
    let nodes: HashMap<String, bool> = insts.iter().map(|i| (i.node.to_lowercase(), i.cockpit)).collect();
    let glow: HashMap<String, [f32; 3]> = insts.iter().filter_map(|i| {
        Some((i.node.to_lowercase(), mats.get(i.material)?.prop("ksEmissive")?.v3))
    }).filter(|(_, e)| e.iter().any(|v| *v >= LAMP)).collect();
    let mut want = wanted(car);
    let mut seen = std::collections::HashSet::new();
    want.retain(|w| match nodes.get(&w.node) {
        Some(true) => seen.insert(w.node.clone()),
        Some(false) => {
            p.notes.push(format!("leds: {} is not in the cockpit - left as it is", w.node));
            false
        }
        None => {
            p.notes.push(format!("leds: {} is not a mesh of the kn5", w.node));
            false
        }
    });
    let slot = slots(&want.iter().map(|w| w.series).collect::<Vec<_>>());
    if want.len() > MOST {
        p.notes.push(format!("leds: {} LEDs on the game's {MOST}, neighbours of a series together, {} left out", want.len(), slot.iter().filter(|s| s.is_none()).count()));
    }
    for (w, index) in want.into_iter().zip(slot) {
        let Some(index) = index else { continue };
        hints.leds.insert(w.node.clone());
        hints.groups.insert(w.node.clone(), format!("led{index}"));
        let painted = w.series.is_some() || matches!(w.what, LedKind::Fuel(_));
        let own = glow.get(&w.node);
        let (colour, guess) = match (w.colour, own) {
            (Ok(c), _) => (c, false),
            // the mod gives it in the light's material
            (Err(_), Some(e)) => (fx::hue(*e), false),
            (Err(c), None) => (c, true),
        };
        p.leds.push(Led { index, node: w.node, what: w.what, colour, painted, guess, lamp: own.is_some() });
    }
    // one light, one rpm: halfway between its first and last segment's
    let mut rpms: BTreeMap<usize, (f32, f32)> = BTreeMap::new();
    for l in &p.leds {
        if let LedKind::Rpm(r, _) = l.what {
            let e = rpms.entry(l.index).or_insert((r, r));
            *e = (e.0.min(r), e.1.max(r));
        }
    }
    for l in p.leds.iter_mut() {
        if let (LedKind::Rpm(r, _), Some((a, b))) = (&mut l.what, rpms.get(&l.index)) {
            *r = (a + b) / 2.0;
        }
    }
    p.notes.push(format!("leds: {} LED(s) ({} shift light(s)), limiter {:.0} rpm", p.leds.len(),
        p.leds.iter().filter(|l| matches!(l.what, LedKind::Rpm(..))).count(), p.limiter));
    p
}

/// How far behind a light the parts it lies over are looked for (metres).
const LAYERS: f64 = 0.003;

/// The triangles of a mesh in AC1's world.
fn world_tris(i: &Inst) -> Vec<[[f64; 3]; 3]> {
    (0..i.mesh.index_count() / 3).map(|t| [0, 1, 2].map(|j| {
        let q = i.mesh.position(i.mesh.index(t * 3 + j) as usize);
        frame::xform(&i.world, [q[0] as f64, q[1] as f64, q[2] as f64])
    })).collect()
}

fn area(tris: &[[[f64; 3]; 3]]) -> f64 {
    tris.iter().map(|t| {
        let e = [1, 2].map(|j| [0, 1, 2].map(|a| t[j][a] - t[0][a]));
        let n = cross(e[0], e[1]);
        dot(n, n).sqrt() / 2.0
    }).sum()
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = dot(a, a).sqrt();
    (l > 1e-12 && l.is_finite()).then(|| a.map(|x| x / l))
}

/// A flat part seen from its front: middle, right, up, towards the viewer,
/// half its width and height, and how deep it is itself.
struct Pane {
    c: [f64; 3],
    x: [f64; 3],
    y: [f64; 3],
    n: [f64; 3],
    half: [f64; 2],
    thick: f64,
}

impl Pane {
    /// None when it is not flat to 1 mm, or a tenth of its length (a row of
    /// shift lights over a curved dash).
    fn of(i: &Inst) -> Option<Pane> {
        let tris = world_tris(i);
        let mut n = [0.0; 3];
        let mut facing = [0.0; 3];
        let (mut long, mut most) = ([0.0; 3], 0.0);
        for t in &tris {
            let e = [0, 1, 2].map(|j| [0, 1, 2].map(|a| t[(j + 1) % 3][a] - t[j][a]));
            let a = cross(e[0], e[1]);
            // windings may differ within a mesh: add them up one way
            let s = if dot(a, n) < 0.0 { -1.0 } else { 1.0 };
            for k in 0..3 {
                n[k] += s * a[k];
            }
            for d in e {
                if dot(d, d) > most {
                    (long, most) = (d, dot(d, d));
                }
            }
        }
        for v in 0..i.mesh.vertex_count {
            let d = frame::xdir(&i.world, i.mesh.normal(v).map(|x| x as f64));
            for k in 0..3 {
                facing[k] += d[k];
            }
        }
        let mut n = unit(n)?;
        if dot(n, facing) < 0.0 {
            n = n.map(|x| -x);
        }
        // the longest edge that is a side, not a diagonal, would do as well:
        // the box below only has to hold the part
        let x = unit([0, 1, 2].map(|k| long[k] - dot(long, n) * n[k]))?;
        let y = cross(n, x);
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in tris.iter().flatten() {
            for (k, a) in [x, y, n].iter().enumerate() {
                lo[k] = lo[k].min(dot(*p, *a));
                hi[k] = hi[k].max(dot(*p, *a));
            }
        }
        let thick = hi[2] - lo[2];
        if !(thick < f64::max(0.001, (hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.1)) {
            return None;
        }
        let m = [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0);
        Some(Pane { c: [0, 1, 2].map(|k| x[k] * m[0] + y[k] * m[1] + n[k] * m[2]), x, y, n, half: [(hi[0] - lo[0]) / 2.0, (hi[1] - lo[1]) / 2.0], thick })
    }

    /// A point as seen from the front: right, up, how far back.
    fn seen(&self, p: [f64; 3]) -> [f64; 3] {
        let d = [0, 1, 2].map(|k| p[k] - self.c[k]);
        [dot(d, self.x), dot(d, self.y), -dot(d, self.n)]
    }

    /// Some 200 points spread over the part itself (its box may take in the
    /// neighbours of a slanted segment), as `seen`.
    fn points(&self, tris: &[[[f64; 3]; 3]]) -> Vec<[f64; 3]> {
        let n = (200.0 / tris.len().max(1) as f64).sqrt().ceil().max(1.0) as usize;
        let all: Vec<[f64; 3]> = tris.iter().flat_map(|t| {
            let q = t.map(|p| self.seen(p));
            // the middles of its n x n equal parts
            (0..n).flat_map(move |i| (0..2 * (n - i) - 1).map(move |j| {
                let up = (j % 2) as f64;
                let (a, b) = ((i as f64 + (1.0 + up) / 3.0) / n as f64, ((j / 2) as f64 + (1.0 + up) / 3.0) / n as f64);
                [0, 1, 2].map(|k| q[0][k] + a * (q[1][k] - q[0][k]) + b * (q[2][k] - q[0][k]))
            }))
        }).collect();
        let step = all.len().div_ceil(400).max(1);
        all.into_iter().step_by(step).collect()
    }

    /// How deep behind points of the part a mesh lies, for each point it is
    /// behind of by `least` or more.
    fn behind(&self, tris: &[[[f64; 3]; 3]], at: &[[f64; 3]], least: f64) -> Vec<Option<f64>> {
        let mut out = vec![None; at.len()];
        for t in tris {
            let q = t.map(|p| self.seen(p));
            if q.iter().all(|p| p[2] < least - self.thick) || q.iter().all(|p| p[2] > LAYERS + self.thick)
                || (0..2).any(|k| q.iter().all(|p| p[k] < -self.half[k]) || q.iter().all(|p| p[k] > self.half[k])) {
                continue;
            }
            let area = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
            if area.abs() < 1e-14 {
                continue;
            }
            for (o, p) in out.iter_mut().zip(at) {
                let w1 = ((p[0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (p[1] - q[0][1])) / area;
                let w2 = ((q[1][0] - q[0][0]) * (p[1] - q[0][1]) - (p[0] - q[0][0]) * (q[1][1] - q[0][1])) / area;
                if w1 < 0.0 || w2 < 0.0 || w1 + w2 > 1.0 {
                    continue;
                }
                let d = q[0][2] + w1 * (q[1][2] - q[0][2]) + w2 * (q[2][2] - q[0][2]) - p[2];
                if d >= least && d < LAYERS && o.is_none_or(|x| d < x) {
                    *o = Some(d);
                }
            }
        }
        out
    }
}

/// What a light lies over.
#[derive(Clone, Copy, PartialEq)]
enum Under {
    /// a light that comes on before it
    Light,
    /// see-through artwork: figures, icons
    Figures,
    /// the display's back, a lamp's lens: from behind it nothing is seen
    Solid,
}

/// Where a light that covers other parts goes: how far back, given how deep
/// each part behind it lies at each of the light's points. Between those to
/// stay in sight and the first solid one. Without room there figures stay
/// covered, but not an earlier light: the later one goes behind it, seen or
/// not. None when it covers nothing.
fn set_back(behind: &[(Under, Vec<Option<f64>>)]) -> Option<f64> {
    let depths = |u: Under| behind.iter().filter(move |(k, _)| *k == u).flat_map(|(_, d)| d.iter().flatten().copied());
    let back = depths(Under::Solid).fold(f64::MAX, f64::min);
    let deepest = depths(Under::Light).chain(depths(Under::Figures).filter(|d| *d < back)).reduce(f64::max)?;
    Some(if back == f64::MAX || back <= deepest { deepest + 0.0002 } else { (deepest + back) / 2.0 })
}

/// AC1 hides a warning or a bar that is off; the game leaves it there, dark.
/// One that lies over other parts of a display goes behind them, or it blots
/// them out for as long as it is off: the RSS Mercer's "FUEL LEVEL LOW" lies
/// 0.4 mm over its rev bar. Of two in one place (its green to red shift
/// lights, and the same ones in blue for the last rpm) the later one does.
pub fn uncover(insts: &mut [Inst], mats: &[Material], p: &LedPlan) -> Vec<String> {
    let lights: HashMap<&str, f32> = p.leds.iter().filter(|l| l.painted).map(|l| (l.node.as_str(), match l.what {
        LedKind::Rpm(r, _) => r,
        LedKind::Fuel(_) => f32::MAX,
    })).collect();
    let turn: Vec<Option<f32>> = insts.iter().map(|i| lights.get(i.node.to_lowercase().as_str()).copied().filter(|_| i.cockpit)).collect();
    let mut order: Vec<(usize, Pane)> = insts.iter().enumerate()
        .filter(|(k, _)| turn[*k].is_some())
        .filter_map(|(k, i)| Pane::of(i).map(|q| (k, q))).collect();
    // the ones farthest back first: they keep their order
    order.sort_by(|(a, p), (b, q)| dot(p.c, p.n).total_cmp(&dot(q.c, q.n)).then(a.cmp(b)));
    let mut moved: Vec<(String, f64)> = Vec::new();
    for (k, pane) in order {
        let own = world_tris(&insts[k]);
        let (at, size) = (pane.points(&own), area(&own));
        let reach = pane.half[0].hypot(pane.half[1]) + LAYERS;
        let behind: Vec<(Under, Vec<Option<f64>>)> = insts.iter().enumerate().filter(|(j, i)| *j != k && i.cockpit).filter_map(|(j, i)| {
            // most of a cockpit is nowhere near it
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            for v in 0..i.mesh.vertex_count {
                let q = i.mesh.position(v);
                let q = frame::xform(&i.world, [q[0] as f64, q[1] as f64, q[2] as f64]);
                for a in 0..3 {
                    lo[a] = lo[a].min(q[a]);
                    hi[a] = hi[a].max(q[a]);
                }
            }
            if (0..3).any(|a| hi[a] < pane.c[a] - reach || lo[a] > pane.c[a] + reach) {
                return None;
            }
            let (under, least) = match (turn[j], turn[k]) {
                // a later light sees to itself
                (Some(a), Some(b)) if a > b => return None,
                (Some(a), Some(b)) if a < b => (Under::Light, -2e-5),
                (Some(_), _) => (Under::Light, 1e-5),
                _ => match mats.get(i.material) {
                    // clear glass has nothing to show
                    Some(m) if m.shader.to_lowercase().contains("glass") || m.name.to_lowercase().contains("glass") => return None,
                    Some(m) if m.blend_mode == 1 || m.alpha_tested => (Under::Figures, 1e-5),
                    _ => (Under::Solid, 1e-5),
                },
            };
            let tris = world_tris(i);
            let d = pane.behind(&tris, &at, least);
            let over = d.iter().flatten().count() as f64 / at.len().max(1) as f64 * size;
            // the edges of neighbours in a row may overlap (the Volvo FH's)
            let covered = if under == Under::Light { over > 0.5 * area(&tris) } else { over > 0.0 };
            covered.then_some((under, d))
        }).collect();
        if let Some(d) = set_back(&behind) {
            let t = frame::translation(pane.n.map(|x| -x * d));
            insts[k].world = frame::mul(&insts[k].world, &t);
            moved.push((insts[k].node.clone(), d));
        }
    }
    if moved.is_empty() {
        return Vec::new();
    }
    vec![format!("leds: behind the display parts they lie over, as AC1 hides them while off: {}",
        moved.iter().map(|(n, d)| format!("{n} ({:.2} mm)", d * 1000.0)).collect::<Vec<_>>().join(", "))]
}

fn instance(led: usize, value: f32, colour: [f32; 3], blink: Option<f32>, intensity: f32) -> Msg {
    let mut m = Msg::default();
    if led != 0 {
        m.set_varint(1, led as u64);
    }
    if value != 0.0 {
        m.set_f32(2, value);
    }
    match blink {
        Some(t) => {
            m.set_f32(6, t);
            m.set_f32(7, intensity);
            m.set_f32(8, t);
        }
        None => {
            m.set_f32(6, 1.0);
            m.set_f32(7, intensity);
        }
    }
    m.push(20, Val::Msg(fx::vec_msg(&colour)));
    m.push(21, Val::Msg(Msg::default()));
    m
}

/// The rpm from which the game goes by its limiter list alone: the engine's
/// limiter, or where the mod's lights start to blink (once the last blinking
/// one is on). The lights left come on with it, so it waits until they are
/// less than a tenth early.
fn limiter_rpm(p: &LedPlan) -> f32 {
    let lim = p.limiter.max(1000.0);
    let (mut from, mut last) = (f32::MAX, 0.0f32);
    for l in &p.leds {
        if let LedKind::Rpm(r, blink) = l.what {
            last = last.max(r.min(lim) * 0.9);
            if let Some((b, _)) = blink {
                from = from.min(b);
                last = last.max(r);
            }
        }
    }
    if from == f32::MAX { lim } else { from.max(last).min(lim) }
}

/// The `.carledsystem` from the donor's: every group emptied, ours filled.
///
/// Above `engine_limiter_rpm` the game reads the limiter list and no longer
/// the rpm one, every entry of it on (AssettoCorsaEVO.exe, 20 Dec 2026), and
/// a stock car has each of its rpm lights in both. Ours had only blinking
/// ones there: a rev bar would go dark at the limiter. One missing there
/// that comes on later never does (the last of the Volvo FH's).
pub fn led_system(tmpl: &Msg, p: &LedPlan) -> Msg {
    let lim = limiter_rpm(p);
    let mut groups: BTreeMap<u32, Vec<Msg>> = BTreeMap::new();
    let mut done = std::collections::HashSet::new();
    for l in p.leds.iter().filter(|l| done.insert(l.index)) {
        match l.what {
            LedKind::Rpm(r, blink) => {
                // never past the engine's limiter
                let r = r.min(p.limiter.max(1000.0) * 0.995);
                groups.entry(1).or_default().push(instance(l.index, r, l.colour, None, 1.0));
                groups.entry(3).or_default().push(instance(l.index, r, l.colour, blink.map(|(_, hz)| 0.5 / hz.max(1.0)), 1.0));
            }
            LedKind::Fuel(lt) => groups.entry(4).or_default().push(instance(l.index, lt, l.colour, None, 0.5)),
        }
    }
    let mut out = Msg::default();
    let mut limiter_done = false;
    for f in &tmpl.fields {
        match (&f.val, f.num) {
            // the limiter (varint); the trailing fixed32 f33 is kept below
            (Val::Varint(_), 33) => {
                out.set_varint(33, lim.round() as u64);
                limiter_done = true;
            }
            (Val::F32(_), 33) | (_, 35) => out.fields.push(f.clone()),
            (Val::Bytes(_), n) | (Val::Msg(_), n) => {
                let mut g = Msg::default();
                // repeated groups (light stages, gearbox, performances) keep their count
                if let Some(v) = groups.remove(&n) {
                    for i in v {
                        g.push(1, Val::Msg(i));
                    }
                }
                out.fields.push(Field { num: n, val: Val::Msg(g) });
            }
            _ => out.fields.push(f.clone()),
        }
    }
    for (n, v) in groups {
        let mut g = Msg::default();
        for i in v {
            g.push(1, Val::Msg(i));
        }
        let at = out.fields.iter().position(|x| x.num == 35).unwrap_or(out.fields.len());
        out.fields.insert(at, Field { num: n, val: Val::Msg(g) });
    }
    if !limiter_done {
        let at = out.fields.iter().position(|x| x.num == 35).unwrap_or(out.fields.len());
        out.fields.insert(at, Field { num: 33, val: Val::Varint(lim.round() as u64) });
    }
    out
}

/// The inputs an LED material needs for the game to switch it: `LedMask`
/// (the number the shader finds the mask by) and `Led01`..`Led26` (each
/// light's brightness, 0 until the game sets it). A mask without its input is
/// none at all to the shader, which then shows the part lit as painted, for
/// good. Our template has the old form 8 of 158 stock LED materials have,
/// with neither: no converted LED ever went out (the RSS Mercer's "FUEL LEVEL
/// LOW" glowing with 50 litres on board, 30 Dec 2026).
fn switchable(m: &mut Msg) {
    let has = |m: &Msg, n: &str| m.subs(4).iter().any(|p| p.str(1).as_deref() == Some(n));
    if !has(m, "LedMask") {
        set_prop(m, "LedMask", &[]);
    }
    for k in 1..=MOST {
        let n = format!("Led{k:02}");
        if !has(m, &n) {
            // as stock writes it: a 0 that is there
            let (mut p, mut v) = (Msg::default(), Msg::default());
            v.set_f32(1, 0.0);
            p.set_str(1, &n);
            p.set(2, Val::Msg(v));
            m.push(4, Val::Msg(p));
        }
        set_prop(m, &format!("ColorLed{k:02}"), &[1.0, 1.0, 1.0, 0.0]);
    }
}

/// Cut an LED material loose from the stock one it is built on. A child
/// (f20 its parent) has only what its f21 / f22 lists mark as its own ({name,
/// 1}); all else, the mask and the pictures too, comes from the parent. Ours
/// marked nothing, so the game ran every light on the stock `led_1` mask and
/// drew its row of lenses: the RSS Mercer's bar went by the light of its
/// 6600 rpm shift light, and those by the fuel light (in game, 30 Dec 2026).
fn stand_alone(m: &mut Msg) {
    m.fields.retain(|f| !matches!(f.num, 20..=22));
}

/// After the body: LED materials (VehicleLed, one uniform LedMask each),
/// the LED system, the actor's LED batches.
pub fn write(files: &mut Files, id: &str, plan: &Plan, insts: &[Inst], lp: &LedPlan, written: &[(String, Kind, usize, bool, String)]) -> Result<Vec<String>> {
    let base = format!("content\\cars\\{id}");
    let mut notes = Vec::new();
    let mut batches = Vec::new();
    let mut lp = LedPlan { leds: lp.leds.clone(), limiter: lp.limiter, template: lp.template.clone(), notes: Vec::new() };
    for s in plan.sections.iter().filter(|s| s.kind == Kind::Led) {
        let Some(led) = s.parts.iter().find_map(|(ii, _)| lp.leds.iter().find(|l| l.node == insts[*ii].node.to_lowercase())).cloned() else { continue };
        let Some((_, _, _, _, mat)) = written.iter().find(|w| w.0 == s.name) else { continue };
        let generic = files.get(mat).and_then(|b| Msg::parse(b).ok()).unwrap_or_default();
        let Some(mut m) = lp.template.clone() else {
            notes.push("leds: the donor has no INT_LED material - LEDs left generic".into());
            break;
        };
        stand_alone(&mut m);
        // the AC1 diffuse is both the look and the emission
        let tex = get_slot(&generic, "Base_BaseColorMap");
        let light = crate::car::lights::glow_map(files, &generic);
        let mut look = crate::car::panes::Look::default();
        if let Some((_, img)) = &light {
            for (ii, _) in &s.parts {
                look.add(&crate::car::panes::look(&insts[*ii], img));
            }
        }
        // one painted in colours of its own shows those
        if led.guess && look.chroma() > 0.2 {
            for l in lp.leds.iter_mut().filter(|l| l.index == led.index) {
                l.colour = [1.0; 3];
            }
        }
        for slot in ["Base_NormalMap", "RoughnessMap", "txRoughness"] {
            set_slot(&mut m, slot, "");
        }
        set_prop(&mut m, "Base_HasNormalMap", &[0.0]);
        match &tex {
            Some(t) => {
                set_slot(&mut m, "Base_BaseColorMap", t);
                set_slot(&mut m, "Base_EmissiveMap", light.as_ref().map_or(t, |(g, _)| g));
                // its shape is cut from the picture by alpha, which an LED
                // material has no map for: its light, black around it
                if let (Some((g, _)), true) = (&light, get_prop(&generic, "Base_HasOpacityMap", 1).is_some_and(|v| v[0] > 0.5)) {
                    set_slot(&mut m, "Base_BaseColorMap", g);
                }
                // AC1 hides a bar or a warning while it is off: dark here,
                // or its green to red paint would look lit by day. The shader
                // multiplies the two only with the switch on: off, the picture
                // alone is shown (the RSS Mercer's "FUEL LEVEL LOW" readable
                // with 50 litres on board, in game, 30 Dec 2026)
                if led.painted {
                    set_prop(&mut m, "Base_Basecolor", &[0.05, 0.05, 0.05, 0.0]);
                    set_prop(&mut m, "Modulation_BaseBaseColor", &[1.0]);
                }
                // on a digital display black, and no brighter than its dials
                let screen = led.painted && crate::car::lights::is_screen(&s.name, t);
                if screen {
                    set_prop(&mut m, "Base_Basecolor", &[0.0, 0.0, 0.0, 0.0]);
                }
                if screen && !led.lamp {
                    let k = crate::car::lights::dial_strength(materials::SCREEN_LIGHT, look.glow() as f32).max(0.2);
                    set_prop(&mut m, "Base_EmissiveIntensity", &[k]);
                } else if led.lamp {
                    // as bright as a stock light, or the sun drowns it (the
                    // RSS Mercer's shift lights, a soft grey spot of its
                    // display's picture, in game by day, 30 Dec 2026). Not
                    // the bar of a digital cluster (the BMW G20's, 15)
                    let parts: Vec<&Inst> = s.parts.iter().map(|(ii, _)| &insts[*ii]).collect();
                    if let Some(g) = crate::car::lights::lamp_map(files, &generic, &parts) {
                        set_slot(&mut m, "Base_EmissiveMap", &g);
                    }
                }
                set_prop(&mut m, "Base_HasBaseColorMap", &[1.0]);
                set_prop(&mut m, "Base_HasEmissiveMap", &[1.0]);
            }
            None => {
                set_slot(&mut m, "Base_BaseColorMap", "");
                set_prop(&mut m, "Base_HasBaseColorMap", &[0.0]);
                let w = format!("{base}\\texture\\leds\\led_white.texture");
                if files.get(&w).is_none() {
                    fx::uniform_texture(files, &w, [255, 255, 255, 255], false);
                }
                set_slot(&mut m, "Base_EmissiveMap", &w);
                set_prop(&mut m, "Base_HasEmissiveMap", &[1.0]);
            }
        }
        let v = (led.index * 10).min(250) as u8;
        let mp = format!("{base}\\texture\\leds\\led_mask_{:02}.texture", led.index + 1);
        fx::uniform_texture(files, &mp, [v, v, v, 255], false);
        set_slot(&mut m, "LedMask", &mp);
        switchable(&mut m);
        files.put(mat, m.encode());
        batches.push(s.name.clone());
    }
    let ap = format!("{base}\\{id}.actor");
    let Some(mut actor) = files.get(&ap).and_then(|b| Msg::parse(b).ok()) else { return Ok(notes) };
    let car = actor.msg_mut(103)?;
    let path = car.str(102).unwrap_or_else(|| format!("{base}\\instruments\\{id}.carledsystem"));
    let tmpl = files.get(&path).and_then(|b| Msg::parse(b).ok()).unwrap_or_default();
    files.put(&path, led_system(&tmpl, &lp).encode());
    car.set_str(102, &path);
    // LED batches: our LED sections (the clean-up emptied the donor's)
    {
        let lb = car.msg_mut(26)?;
        lb.remove(1);
        let rest: Vec<Field> = lb.fields.drain(..).collect();
        for b in &batches {
            lb.push(1, Val::Bytes(b.as_bytes().to_vec()));
        }
        lb.fields.extend(rest);
    }
    files.put(&ap, actor.encode());
    notes.push(format!("leds: {} LED material(s), LED system with {} rule(s), limiter {:.0}", batches.len(),
        [1, 3, 4].iter().filter_map(|n| led_system(&tmpl, &lp).sub(*n)).map(|g| g.subs(1).len()).sum::<usize>(), limiter_rpm(&lp)));
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_bar_shares_the_games_lights() {
        // few enough: one each
        assert_eq!(slots(&[None, Some(0), Some(0)]), vec![Some(0), Some(1), Some(2)]);
        // the Mercer's: a fuel light and an 80-segment bar
        let mut w = vec![Some(2); 80];
        w.push(None);
        let s = slots(&w);
        assert!(s.iter().all(|x| x.is_some_and(|x| x < MOST)));
        assert_eq!(s[80], Some(0));
        assert_eq!((s[0], s[79]), (Some(1), Some(25)));
        // in order, 3 or 4 segments to a light
        assert!(s[..80].windows(2).all(|p| p[1] == p[0] || p[1] == p[0].map(|x| x + 1)));
        for x in 1..26 {
            assert!((3..=4).contains(&s[..80].iter().filter(|v| **v == Some(x)).count()));
        }
        // two bars and more single lights than there are: every bar has some
        let w: Vec<Option<usize>> = std::iter::repeat_n(None, 30).chain(std::iter::repeat_n(Some(0), 10)).chain(std::iter::repeat_n(Some(1), 50)).collect();
        let s = slots(&w);
        assert_eq!(s.iter().filter(|x| x.is_none()).count(), 6);
        assert!(s[30..].iter().all(|x| x.is_some_and(|x| (24..26).contains(&x))));
    }

    #[test]
    fn no_leds_empties_every_group() {
        let mut t = Msg::default();
        let mut g = Msg::default();
        g.push(1, Val::Msg(instance(3, 4200.0, [0.0, 1.0, 0.0], None, 1.0)));
        t.push(1, Val::Msg(g));
        t.push(19, Val::Msg(Msg::default()));
        t.push(19, Val::Msg(Msg::default()));
        t.set_varint(33, 6000);
        t.push(35, Val::Bytes(vec![0, 0, 0x48, 0x42]));
        t.push(33, Val::F32(2.0f32.to_le_bytes()));
        let p = LedPlan { limiter: 7200.0, ..Default::default() };
        let m = led_system(&t, &p);
        assert!(m.sub(1).unwrap().subs(1).is_empty());
        assert_eq!(m.subs(19).len(), 2);
        assert_eq!(m.varint(33), Some(7200));
        assert!(matches!(m.fields.last().unwrap().val, Val::F32(_)));
    }

    #[test]
    fn shift_lights_stay_below_the_limiter() {
        let p = LedPlan { limiter: 7000.0, leds: vec![Led { index: 0, node: "a".into(), what: LedKind::Rpm(7500.0, Some((7200.0, 8.0))), colour: [1.0, 0.0, 0.0], painted: false, guess: false, lamp: false }], ..Default::default() };
        let m = led_system(&Msg::default(), &p);
        let r = m.sub(1).unwrap().subs(1)[0].f32(2).unwrap();
        assert!(r < 7000.0);
        assert_eq!(m.sub(3).unwrap().subs(1).len(), 1);
    }

    fn rev(index: usize, rpm: f32, blink: Option<(f32, f32)>) -> Led {
        Led { index, node: format!("l{index}"), what: LedKind::Rpm(rpm, blink), colour: [1.0; 3], painted: true, guess: true, lamp: false }
    }

    #[test]
    fn a_rev_bar_stays_lit_at_the_limiter() {
        // nothing blinks: every light in both lists, steady
        let p = LedPlan { limiter: 7000.0, leds: (0..5).map(|i| rev(i, 5000.0 + 400.0 * i as f32, None)).collect(), ..Default::default() };
        let m = led_system(&Msg::default(), &p);
        let (rpm, lim) = (m.sub(1).unwrap().subs(1), m.sub(3).unwrap().subs(1));
        assert_eq!((rpm.len(), lim.len()), (5, 5));
        assert!(lim.iter().all(|i| i.f32(8).is_none()));
        assert_eq!(m.varint(33), Some(7000));
        // the Mercer's: they blink from 6950 on, its bar beside them does not
        let mut leds: Vec<Led> = (0..5).map(|i| rev(i, 6400.0 + 100.0 * i as f32, Some((6950.0, 5.0)))).collect();
        leds.extend([rev(5, 6950.0, Some((6950.0, 5.0))), rev(6, 3000.0, None), rev(7, 7400.0, None)]);
        let m = led_system(&Msg::default(), &LedPlan { limiter: 7500.0, leds, ..Default::default() });
        assert_eq!(m.varint(33), Some(6950));
        let lim = m.sub(3).unwrap().subs(1);
        // the one for 7400 too, a little early: left out it would never be on
        assert_eq!(lim.iter().map(|i| i.varint(1).unwrap_or(0)).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(lim[0].f32(8), Some(0.1));
        assert_eq!(lim[6].f32(8), None);
        // a blink far below the end of the bar waits for it
        let at = |blink: f32, top: f32| limiter_rpm(&LedPlan { limiter: 9000.0, leds: vec![rev(0, blink, Some((blink, 5.0))), rev(1, top, None)], ..Default::default() });
        assert_eq!((at(3400.0, 3600.0), at(5000.0, 8000.0), at(5000.0, 12000.0)), (3400.0, 7200.0, 8100.0));
    }

    #[test]
    fn short_series_keep_a_light_each() {
        // the Mercer's: a fuel light, 5 shift lights, a blue one, 80 segments
        let mut w = vec![None];
        w.extend(vec![Some(1); 5]);
        w.push(Some(2));
        w.extend(vec![Some(3); 80]);
        let s = slots(&w);
        assert!(s.iter().all(|x| x.is_some_and(|x| x < MOST)));
        let of = |r: std::ops::Range<usize>| s[r].iter().flatten().collect::<std::collections::HashSet<_>>().len();
        assert_eq!((of(0..1), of(1..6), of(6..7), of(7..87), of(0..87)), (1, 5, 1, 19, 26));
    }

    #[test]
    fn a_light_is_not_run_by_the_stock_mask() {
        let mut m = Msg::default();
        m.set_str(1, "VehicleLed");
        set_slot(&mut m, "LedMask", "a.texture");
        m.set_str(20, "content\\cars\\common_assets\\textures\\led\\led_1\\INT_LEDS_RACING_1.material");
        for n in [21, 22] {
            let mut own = Msg::default();
            own.set_str(1, "LedMask");
            own.set_varint(2, 0);
            m.push(n, Val::Msg(own));
        }
        stand_alone(&mut m);
        assert_eq!(m.fields.iter().map(|f| f.num).collect::<Vec<_>>(), [1, 5]);
    }

    #[test]
    fn an_led_material_has_every_switch() {
        let mut m = Msg::default();
        switchable(&mut m);
        let names: Vec<String> = m.subs(4).iter().filter_map(|p| p.str(1)).collect();
        assert_eq!(names.len(), 53);
        assert!(names.contains(&"LedMask".to_string()) && names.contains(&"Led01".to_string()) && names.contains(&"ColorLed26".to_string()));
        // byte for byte a stock material's (ks_mazda_mx5_nd_cup int_led)
        let led01 = m.subs(4).into_iter().find(|p| p.str(1).as_deref() == Some("Led01")).unwrap();
        assert_eq!(led01.encode(), b"\x0a\x05Led01\x12\x05\x0d\x00\x00\x00\x00");
        let mask = m.subs(4).into_iter().find(|p| p.str(1).as_deref() == Some("LedMask")).unwrap();
        assert_eq!(mask.encode(), b"\x0a\x07LedMask\x12\x00");
        // and once only
        switchable(&mut m);
        assert_eq!(m.subs(4).len(), 53);
    }

    #[test]
    fn a_dark_light_goes_behind_what_it_covers() {
        use Under::*;
        let some = |u: Under, d: f64, n: usize| (u, (0..20).map(|i| (i < n).then_some(d)).collect::<Vec<_>>());
        // a bar 0.4 mm behind it in places, the display's back 0.9 mm behind
        let d = set_back(&[some(Light, 0.0004, 6), some(Solid, 0.0009, 20)]).unwrap();
        assert!((d - 0.00065).abs() < 1e-9);
        // only the back, a lens under part of it, or nothing: it stays
        assert!(set_back(&[some(Solid, 0.0009, 20)]).is_none());
        assert!(set_back(&[some(Solid, 0.0009, 5)]).is_none());
        assert!(set_back(&[]).is_none());
        // in one place with an earlier light, no back to stop at
        assert!((set_back(&[some(Light, 0.0, 10)]).unwrap() - 0.0002).abs() < 1e-9);
        // figures behind the back are not covered by it
        assert!(set_back(&[some(Solid, 0.0009, 20), some(Figures, 0.002, 5)]).is_none());
        // the same shift lights again in blue, a lens close under them: behind them all the same
        assert!((set_back(&[some(Light, 0.0003, 10), some(Solid, 0.0002, 20)]).unwrap() - 0.0005).abs() < 1e-9);
    }

    #[test]
    fn a_slanted_segment_does_not_cover_its_neighbour() {
        let pane = Pane { c: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], n: [0.0, 0.0, 1.0], half: [0.004, 0.005], thick: 0.0 };
        // two slanted segments side by side, 0.1 mm apart
        let seg = |x: f64, z: f64| {
            let (a, b, c, d) = ([x - 0.004, -0.005, z], [x + 0.0009, -0.005, z], [x + 0.004, 0.005, z], [x - 0.0009, 0.005, z]);
            [[a, b, c], [a, c, d]]
        };
        let at = pane.points(&seg(0.0, 0.0));
        assert!(at.len() >= 200 && at.iter().all(|p| p[2] == 0.0 && p[0].abs() <= 0.004 && p[1].abs() <= 0.005));
        let hits = |t: &[[[f64; 3]; 3]]| pane.behind(t, &at, -2e-5).iter().flatten().count();
        assert_eq!(hits(&seg(0.005, 0.0)), 0);
        // the same outline 0.4 mm behind it: all of it
        assert_eq!(hits(&seg(0.0, -0.0004)), at.len());
        assert!(pane.behind(&seg(0.0, -0.0004), &at, 1e-5).iter().all(|d| (d.unwrap() - 0.0004).abs() < 1e-9));
    }
}
