//! AC1 car data written for Custom Shaders Patch's extended physics, put into
//! AC1's own keys, so every physics stage reads it like any other car's.
//!
//! Found on the Spec Racer Ford Gen 2 (OverTake, 16 and 30 Dec 2026), whose
//! numbers AC1 alone cannot read:
//! - suspension `TYPE=COSMIC`: the axle as bodies and joints. `J<n>` is a ball
//!   joint (BODY_A, BODY_B, POS), `DJ<n>` a rod between two points (POS_A on
//!   BODY_A, POS_B on BODY_B), `STEER_JOINT_<n>` the steering or toe rod.
//!   Positions are in AC1's own axes (x inboard, y up, z forward, from the
//!   wheel centre). An arm is a body with two ball joints on the chassis and
//!   one on the hub, or two rods that meet on the hub. Two arms and a steering
//!   rod are AC1's double wishbone, point for point ([`adapt`]);
//! - its springs and dampers: `[FRONT_COILOVER_0]` sits between two bodies, so
//!   its RATE is at the spring, not at the wheel. The wheel rate is RATE x
//!   (spring travel per wheel travel)^2, that ratio solved from the arms. The
//!   preload (PRELOAD_FORCE + RATE x PRELOAD) over the rate is AC1's
//!   ROD_LENGTH. On the Spec Racer Ford this settles both axles within 7 mm of
//!   the design pose, which is where its author measured the ride height;
//! - damper curves (dampers.ini, speed | force at the damper), read as AC1's
//!   slow and fast slopes with the knee between them;
//! - aero.ini `[MAP_<n>]`: lift and drag areas and the front share over the
//!   front and rear ride height ([`aero_maps`]).
//!
//! The tyres' load curves (DY_CURVE / DX_CURVE) are AC1's own keys and are read
//! where the grip is (car/physics/tyres.rs).

use std::collections::BTreeMap;

use super::ini::{self, Ini};

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> Option<V3> {
    let l = len(a);
    (l > 1e-6).then(|| scale(a, 1.0 / l))
}

fn v3(s: &Ini, sec: &str, key: &str) -> Option<V3> {
    let v = s.nums(sec, key);
    (v.len() >= 3).then(|| [v[0], v[1], v[2]])
}

fn body(s: &Ini, sec: &str, key: &str) -> String {
    s.get(sec, key).unwrap_or("").trim().to_uppercase()
}

/// The car's body, or a part of it (`CHASSIS_REAR_0`: the Spec Racer Ford
/// splits its chassis in two with a torsion spring between).
fn chassis(b: &str) -> bool {
    b.starts_with("CHASSIS")
}

fn hub(b: &str) -> bool {
    b == "HUB_L" || b == "HUB"
}

/// One wishbone: its two pivots on the chassis (the front one first) and its
/// ball joint on the hub. `body` is empty for an arm made of two rods.
struct Arm {
    body: String,
    inner: [V3; 2],
    outer: V3,
}

impl Arm {
    fn new(body: String, a: V3, b: V3, outer: V3) -> Arm {
        Arm { body, inner: if a[2] >= b[2] { [a, b] } else { [b, a] }, outer }
    }
}

struct Axle {
    upper: Arm,
    lower: Arm,
    /// the steering (toe) rod: chassis end, hub end
    steer: (V3, V3),
}

/// A rod's (chassis end, other end), and the body at the other end.
fn rod(s: &Ini, sec: &str, joint: &str) -> Option<(V3, V3, String)> {
    let (a, b) = (v3(s, sec, &format!("{joint}_POS_A"))?, v3(s, sec, &format!("{joint}_POS_B"))?);
    let (ba, bb) = (body(s, sec, &format!("{joint}_BODY_A")), body(s, sec, &format!("{joint}_BODY_B")));
    match (chassis(&ba), chassis(&bb)) {
        (true, false) => Some((a, b, bb)),
        (false, true) => Some((b, a, ba)),
        _ => None,
    }
}

/// How far apart two rods' hub ends may be and still be one ball joint, m.
const SAME_JOINT: f64 = 0.02;

/// The axle as a double wishbone, or None when its joints are not one (a strut,
/// five separate links, ...).
fn axle(s: &Ini, sec: &str) -> Option<Axle> {
    let mut arms: Vec<Arm> = Vec::new();
    // arms that are bodies: (name, joints on the chassis, joints on the hub)
    let mut bodies: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();
    for k in 0..32 {
        let Some(p) = v3(s, sec, &format!("J{k}_POS")) else { continue };
        let (a, b) = (body(s, sec, &format!("J{k}_BODY_A")), body(s, sec, &format!("J{k}_BODY_B")));
        let (arm, end) = if chassis(&a) || hub(&a) { (b, a) } else { (a, b) };
        if arm.is_empty() || chassis(&arm) || hub(&arm) {
            continue;
        }
        let i = bodies.iter().position(|x| x.0 == arm).unwrap_or_else(|| {
            bodies.push((arm, Vec::new(), Vec::new()));
            bodies.len() - 1
        });
        if chassis(&end) {
            bodies[i].1.push(p);
        } else if hub(&end) {
            bodies[i].2.push(p);
        }
    }
    for (name, inner, outer) in bodies {
        if inner.len() == 2 && outer.len() == 1 {
            arms.push(Arm::new(name, inner[0], inner[1], outer[0]));
        }
    }
    // arms made of two rods that meet on the hub
    let mut rods: Vec<(V3, V3)> = (0..32).filter_map(|k| rod(s, sec, &format!("DJ{k}"))).filter(|r| hub(&r.2)).map(|r| (r.0, r.1)).collect();
    let mut lone: Vec<(V3, V3)> = Vec::new();
    while !rods.is_empty() {
        let r = rods.remove(0);
        match rods.iter().position(|q| len(sub(q.1, r.1)) < SAME_JOINT) {
            Some(i) => {
                let q = rods.remove(i);
                arms.push(Arm::new(String::new(), r.0, q.0, scale(add(r.1, q.1), 0.5)));
            }
            None => lone.push(r),
        }
    }
    // the steering rod; a rear axle may hold its toe with a plain rod
    let steer = match (0..4).find_map(|k| rod(s, sec, &format!("STEER_JOINT_{k}"))) {
        Some(r) => (r.0, r.1),
        None => lone.pop()?,
    };
    if arms.len() != 2 || !lone.is_empty() {
        return None;
    }
    let (a, b) = (arms.remove(0), arms.remove(0));
    let (upper, lower) = if a.outer[1] >= b.outer[1] { (a, b) } else { (b, a) };
    // two ball joints at one height carry no wheel
    (upper.outer[1] - lower.outer[1] > 0.05).then_some(Axle { upper, lower, steer })
}

/// Solve five linear equations (rows: five coefficients and the right side).
fn solve(mut m: [[f64; 6]; 5]) -> Option<[f64; 5]> {
    for c in 0..5 {
        let p = (c..5).max_by(|a, b| m[*a][c].abs().total_cmp(&m[*b][c].abs()))?;
        if m[p][c].abs() < 1e-9 {
            return None;
        }
        m.swap(c, p);
        let pivot = m[c];
        for (r, row) in m.iter_mut().enumerate() {
            if r != c {
                let k = row[c] / pivot[c];
                for (x, y) in row.iter_mut().zip(pivot) {
                    *x -= k * y;
                }
            }
        }
    }
    Some([0, 1, 2, 3, 4].map(|i| m[i][5] / m[i][i]))
}

impl Axle {
    /// The hub's velocity and turn rate per unit of upward wheel travel: its
    /// five rods keep their lengths.
    fn twist(&self) -> Option<(V3, V3)> {
        let (u, l) = (&self.upper, &self.lower);
        let links = [(u.inner[0], u.outer), (u.inner[1], u.outer), (l.inner[0], l.outer), (l.inner[1], l.outer), self.steer];
        // d . (v + w x b) = 0 with v = (x0, 1, x1), w = (x2, x3, x4)
        let m = links.map(|(a, b)| {
            let d = sub(b, a);
            let c = cross(b, d);
            [d[0], d[2], c[0], c[1], c[2], -d[1]]
        });
        let x = solve(m)?;
        Some(([x[0], 1.0, x[1]], [x[2], x[3], x[4]]))
    }

    /// How far a spring moves per unit of wheel travel: `at` is its end on
    /// `on` (an arm or the hub), `fixed` its end on the chassis.
    fn motion_ratio(&self, on: &str, at: V3, fixed: V3) -> Option<f64> {
        let (v, w) = self.twist()?;
        let hub_at = |p: V3| add(v, cross(w, p));
        let velocity = if hub(on) {
            hub_at(at)
        } else {
            let arm = [&self.upper, &self.lower].into_iter().find(|a| !a.body.is_empty() && a.body == on)?;
            let e = unit(sub(arm.inner[1], arm.inner[0]))?;
            let t = cross(e, sub(arm.outer, arm.inner[0]));
            let turn = dot(hub_at(arm.outer), t) / dot(t, t).max(1e-12);
            scale(cross(e, sub(at, arm.inner[0])), turn)
        };
        let r = dot(unit(sub(at, fixed))?, velocity).abs();
        (0.2..=2.0).contains(&r).then_some(r)
    }
}

/// A damper curve (speed, force) as AC1's slow slope, fast slope and the speed
/// between them: the knee (20 .. 200 mm/s) that follows the curve closest up
/// to 300 mm/s.
fn two_slopes(l: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    let force = |v: f64| ini::lut_at(l, v).unwrap_or(0.0).abs();
    let mut best: Option<(f64, (f64, f64, f64))> = None;
    for i in 2..=20 {
        let knee = i as f64 * 0.01;
        let slow = force(knee) / knee;
        let (mut xy, mut xx) = (0.0, 0.0);
        for j in i + 1..=30 {
            let x = j as f64 * 0.01 - knee;
            xy += x * (force(j as f64 * 0.01) - force(knee));
            xx += x * x;
        }
        let fast = (xy / xx).max(0.0);
        let miss: f64 = (1..=30).map(|j| {
            let v = j as f64 * 0.01;
            let model = if v <= knee { slow * v } else { slow * knee + fast * (v - knee) };
            (model - force(v)).powi(2)
        }).sum();
        if slow > 0.0 && best.as_ref().map(|b| miss < b.0).unwrap_or(true) {
            best = Some((miss, (slow, fast, knee)));
        }
    }
    best.map(|b| b.1)
}

/// The damper curve of an axle's spring `k` at the setup's default click:
/// dampers.ini `[FRONT_C0] BUMP_SLOW_<click>=<lut>`, straight between the
/// clicks it gives.
fn damper_curve(dampers: &Ini, setup: &Ini, data: &BTreeMap<String, String>, sec: &str, k: usize, which: &str) -> Option<Vec<(f64, f64)>> {
    if dampers.num("HEADER", "ENABLE") == Some(0.0) {
        return None;
    }
    let prefix = format!("{which}_SLOW_");
    let mut clicks: Vec<(f64, Vec<(f64, f64)>)> = dampers.section(&format!("{sec}_C{k}"))?.iter().filter_map(|(key, v)| {
        let n: f64 = key.strip_prefix(&prefix)?.parse().ok()?;
        let l = data.get(&v.trim().to_lowercase()).map(|t| ini::lut(t))?;
        (l.len() >= 2).then_some((n, l))
    }).collect();
    clicks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let corner = if sec == "FRONT" { "LF" } else { "LR" };
    let at = setup.num(&format!("DAMPER_{which}_{corner}_C{k}"), "DEFAULT").unwrap_or(clicks.first()?.0);
    let speeds: Vec<f64> = (0..=50).map(|i| i as f64 * 0.01).collect();
    Some(speeds.into_iter().map(|v| {
        let forces: Vec<(f64, f64)> = clicks.iter().map(|(n, l)| (*n, ini::lut_at(l, v).unwrap_or(0.0))).collect();
        (v, ini::lut_at(&forces, at).unwrap_or(0.0))
    }).collect())
}

/// AC1's keys for one side of a damper: slow slope, fast slope, knee.
const DAMPER_KEYS: [(&str, [&str; 3]); 2] = [
    ("BUMP", ["DAMP_BUMP", "DAMP_FAST_BUMP", "DAMP_FAST_BUMPTHRESHOLD"]),
    ("REBOUND", ["DAMP_REBOUND", "DAMP_FAST_REBOUND", "DAMP_FAST_REBOUNDTHRESHOLD"]),
];

/// The axle's springs and dampers at the wheel, as AC1 keys, and what was read.
fn springs(s: &Ini, setup: &Ini, dampers: &Ini, data: &BTreeMap<String, String>, sec: &str, ax: &Axle) -> (Vec<(String, f64)>, String) {
    let mut out: Vec<(String, f64)> = Vec::new();
    let (mut wheel, mut preload, mut said) = (0.0, None::<f64>, Vec::new());
    let mut main: Option<(usize, f64)> = None;
    for k in 0..8 {
        let c = format!("{sec}_COILOVER_{k}");
        let Some((fixed, at, on)) = rod_of_spring(s, &c) else { continue };
        let Some(mr) = ax.motion_ratio(&on, at, fixed) else { continue };
        let Some(rate) = s.num(&c, "RATE").filter(|v| *v > 0.0) else { continue };
        // the mounts give a little, in series with the spring
        let series = s.num(&c, "INSTALL_RATE").filter(|v| *v > 0.0).map(|i| rate * i / (rate + i)).unwrap_or(rate);
        wheel += series * mr * mr;
        if let Some(force) = s.num(&c, "PRELOAD_FORCE") {
            *preload.get_or_insert(0.0) += mr * (force + rate * s.num(&c, "PRELOAD").unwrap_or(0.0));
        }
        said.push(format!("{rate:.0} N/m moving {mr:.2} of the wheel's travel"));
        if main.is_none() {
            main = Some((k, mr));
            // travel from the design pose, at the wheel
            if let Some(gap) = s.num(&c, "BUMPSTOP_GAP").filter(|v| *v > 0.0) {
                out.push(("BUMPSTOP_UP".into(), gap / mr));
            }
            if let Some(droop) = s.num(&c, "MAX_LENGTH").map(|m| m - len(sub(at, fixed))).filter(|v| *v > 0.0) {
                out.push(("BUMPSTOP_DN".into(), droop / mr));
            }
        }
    }
    let Some((k, mr)) = main else { return (Vec::new(), "no spring between an arm and the body".into()) };
    out.push(("SPRING_RATE".into(), wheel));
    if let Some(p) = preload {
        out.push(("ROD_LENGTH".into(), p / wheel));
    }
    let c = format!("{sec}_COILOVER_{k}");
    let mut from = Vec::new();
    for (which, keys) in DAMPER_KEYS {
        let read = match damper_curve(dampers, setup, data, sec, k, which).and_then(|l| two_slopes(&l)) {
            Some(x) => {
                from.push("curves");
                Some(x)
            }
            None => s.num(&c, keys[0]).filter(|v| *v > 0.0).map(|slow| (slow, s.num(&c, keys[1]).unwrap_or(slow * 0.5), s.num(&c, keys[2]).unwrap_or(0.1))),
        };
        if let Some((slow, fast, knee)) = read {
            // force at the wheel = ratio x force at the damper, whose speed is
            // ratio x the wheel's
            out.push((keys[0].into(), slow * mr * mr));
            out.push((keys[1].into(), fast * mr * mr));
            out.push((keys[2].into(), knee / mr));
        }
    }
    (out, format!("spring {} -> {wheel:.0} N/m at the wheel{}", said.join(" + "), if from.is_empty() { "" } else { ", damper curves read" }))
}

/// A spring's (end on the chassis, end on the moving body, that body).
fn rod_of_spring(s: &Ini, sec: &str) -> Option<(V3, V3, String)> {
    let (a, b) = (v3(s, sec, "POS_A")?, v3(s, sec, "POS_B")?);
    let (ba, bb) = (body(s, sec, "BODY_A"), body(s, sec, "BODY_B"));
    match (chassis(&ba), chassis(&bb)) {
        (true, false) => Some((a, b, bb)),
        (false, true) => Some((b, a, ba)),
        _ => None,
    }
}

/// Put every CSP-only suspension it can read into AC1's own keys. Returns
/// notes for the conversion log. An axle whose joints are not a double wishbone
/// is left as it is (car/physics/suspension.rs, `stand_in`).
pub fn adapt(inis: &mut BTreeMap<String, Ini>, data: &BTreeMap<String, String>) -> Vec<String> {
    let mut notes = Vec::new();
    let empty = Ini::default();
    let setup = inis.get("setup.ini").unwrap_or(&empty).clone();
    let dampers = inis.get("dampers.ini").unwrap_or(&empty).clone();
    let Some(s) = inis.get_mut("suspensions.ini") else { return notes };
    for sec in ["FRONT", "REAR"] {
        if !s.get(sec, "TYPE").map(|t| t.trim().eq_ignore_ascii_case("COSMIC")).unwrap_or(false) {
            continue;
        }
        let Some(ax) = axle(s, sec) else { continue };
        let (numbers, said) = springs(s, &setup, &dampers, data, sec, &ax);
        let point = |p: V3| format!("{}, {}, {}", p[0], p[1], p[2]);
        let keys = s.sections.entry(sec.to_string()).or_default();
        keys.insert("TYPE".into(), "DWB".into());
        for (k, p) in [
            ("WBCAR_TOP_FRONT", ax.upper.inner[0]),
            ("WBCAR_TOP_REAR", ax.upper.inner[1]),
            ("WBCAR_BOTTOM_FRONT", ax.lower.inner[0]),
            ("WBCAR_BOTTOM_REAR", ax.lower.inner[1]),
            ("WBTYRE_TOP", ax.upper.outer),
            ("WBTYRE_BOTTOM", ax.lower.outer),
            ("WBCAR_STEER", ax.steer.0),
            ("WBTYRE_STEER", ax.steer.1),
        ] {
            keys.insert(k.into(), point(p));
        }
        for (k, v) in numbers {
            keys.insert(k, format!("{v:.6}"));
        }
        notes.push(format!("physics: [{sec}] CSP suspension (COSMIC) read from its joints as a double wishbone; {said}"));
    }
    notes
}

/// A CSP 2D table: the first line holds the columns, every other line a row's
/// position and its values.
struct Table {
    cols: Vec<f64>,
    rows: Vec<(f64, Vec<f64>)>,
}

impl Table {
    fn parse(text: &str) -> Option<Table> {
        let mut lines = text.trim_start_matches('\u{feff}').lines().map(|l| {
            let l = l.split(';').next().unwrap_or("");
            l.split(|c: char| c.is_whitespace() || c == ',' || c == '|').filter(|x| !x.is_empty()).filter_map(ini::num_of).collect::<Vec<f64>>()
        }).filter(|l| !l.is_empty());
        let mut cols = lines.next()?;
        let mut rows: Vec<(f64, Vec<f64>)> = lines.filter(|l| l.len() >= 2).map(|l| (l[0], l[1..].to_vec())).collect();
        let n = rows.first()?.1.len();
        // a header may start with a value for the corner
        if cols.len() == n + 1 {
            cols.remove(0);
        }
        rows.retain(|r| r.1.len() == n);
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        (cols.len() == n).then_some(Table { cols, rows })
    }

    /// The value at (column, row), straight between the entries, held at the edges.
    fn at(&self, col: f64, row: f64) -> f64 {
        let down: Vec<(f64, f64)> = self.rows.iter().map(|(y, v)| {
            let across: Vec<(f64, f64)> = self.cols.iter().copied().zip(v.iter().copied()).collect();
            (*y, ini::lut_at(&across, col).unwrap_or(0.0))
        }).collect();
        ini::lut_at(&down, row).unwrap_or(0.0)
    }
}

/// aero.ini's `[MAP_<n>]` tables as AC1 wings: one over each axle for the lift,
/// one for the drag at DRAG_OFFSET. EVO's wings read their own height only, so
/// the maps are taken at the car's resting ride heights (`height`, front and
/// rear, m) and stay there (OURS). The columns are the front ride height and
/// the rows the rear one: on the Spec Racer Ford lift and front share rise as
/// the columns fall, and lift as the rows rise, as with any raked floor.
pub fn aero_maps(a: &mut Ini, text: &dyn Fn(&str) -> Option<String>, height: [f64; 2], wheelbase: f64, cg_front: f64) -> Vec<String> {
    let mut notes = Vec::new();
    let maps: Vec<String> = a.names().filter(|n| n.strip_prefix("MAP_").map(|x| x.parse::<u32>().is_ok()).unwrap_or(false)).map(String::from).collect();
    for sec in maps {
        let n = |k: &str, dflt: f64| a.num(&sec, k).unwrap_or(dflt);
        let (front, rear) = (height[0] + n("FRONT_RH_OFFSET", 0.0), height[1] + n("REAR_RH_OFFSET", 0.0));
        let read = |k: &str| a.get(&sec, k).and_then(|f| text(f)).and_then(|t| Table::parse(&t)).map(|t| t.at(front, rear));
        let cl = read("MAP_CL_RH").unwrap_or(0.0) * n("CL_MULT", 1.0);
        let cd = read("MAP_CD_RH").unwrap_or(0.0) * n("CD_MULT", 1.0);
        if cl == 0.0 && cd == 0.0 {
            continue;
        }
        let share = (read("MAP_BALANCE_RH").unwrap_or(0.5) + n("BALANCE_OFFSET", 0.0)).clamp(0.0, 1.0);
        let drag = a.nums(&sec, "DRAG_OFFSET");
        let drag_y = drag.get(1).copied().unwrap_or(0.0);
        let flat = |v: f64| format!("(|-90={v:.5}|90={v:.5}|)");
        for (what, y, z, lift, dragged) in [
            ("FRONT", 0.0, wheelbase * (1.0 - cg_front), cl * share, 0.0),
            ("REAR", 0.0, -wheelbase * cg_front, cl * (1.0 - share), 0.0),
            ("DRAG", drag_y, 0.0, 0.0, cd),
        ] {
            let w = a.sections.entry(format!("WING_{sec}_{what}")).or_default();
            for (k, v) in [
                ("NAME", format!("{sec}_{what}")),
                ("CHORD", "1".to_string()),
                ("SPAN", "1".to_string()),
                ("POSITION", format!("0, {y}, {z:.4}")),
                ("LUT_AOA_CL", flat(lift)),
                ("LUT_AOA_CD", flat(dragged)),
                ("CL_GAIN", "1".to_string()),
                ("CD_GAIN", "1".to_string()),
                ("ANGLE", "0".to_string()),
            ] {
                w.insert(k.to_string(), v);
            }
        }
        notes.push(format!(
            "physics: CSP aero map [{sec}] read at the resting ride heights {:.0} / {:.0} mm: lift area {cl:.3} m2, {:.0} % front, drag area {cd:.3} m2",
            front * 1000.0, rear * 1000.0, share * 100.0
        ));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Spec Racer Ford's front axle.
    const FRONT: &str = "[FRONT]\nTYPE=COSMIC\nBASEY=-0.070\nHUB_MASS=23.0
J0_BODY_A=CHASSIS\nJ0_BODY_B=F_SRF_UCA_BODY\nJ0_POS=0.3905, 0.1334, 0.0127
J1_BODY_A=CHASSIS\nJ1_BODY_B=F_SRF_UCA_BODY\nJ1_POS=0.3905, 0.1080, -0.1588
J2_BODY_A=F_SRF_UCA_BODY\nJ2_BODY_B=HUB_L\nJ2_POS=0.1492, 0.1651, -0.0160
DJ0_BODY_A=CHASSIS\nDJ0_BODY_B=HUB_L\nDJ0_POS_A=0.4731, -0.1270, 0.1143\nDJ0_POS_B=0.0476, -0.0953, 0.0064
DJ1_BODY_A=CHASSIS\nDJ1_BODY_B=HUB_L\nDJ1_POS_A=0.4731, -0.1096, -0.2413\nDJ1_POS_B=0.0476, -0.0953, 0.0064
STEER_JOINT_0_BODY_A=CHASSIS\nSTEER_JOINT_0_BODY_B=F_SRF_TOE_Y_BODY\nSTEER_JOINT_0_POS_A=0.4731, -0.0508, 0.0953\nSTEER_JOINT_0_POS_B=0.0794, -0.0157, 0.1207
DJ2_BODY_A=F_SRF_TOE_Y_BODY\nDJ2_BODY_B=HUB_L\nDJ2_POS_A=0.0794, 0.0843, 0.1207\nDJ2_POS_B=0.0794, -0.0157, 0.1207
[FRONT_COILOVER_0]\nPRELOAD_FORCE=1450\nPRELOAD=0.004\nBODY_A=CHASSIS\nBODY_B=F_SRF_UCA_BODY
POS_A=0.6763, -0.1683, -0.1397\nPOS_B=0.6001, 0.1715, -0.1334\nMIN_LENGTH=0.2633\nMAX_LENGTH=0.3733\nBUMPSTOP_GAP=0.034\nINSTALL_RATE=20960000\nRATE=48160\n";

    fn adapted(susp: &str) -> (Ini, Vec<String>) {
        let mut inis = BTreeMap::new();
        inis.insert("suspensions.ini".to_string(), ini::parse(susp));
        inis.insert("setup.ini".to_string(), ini::parse("[DAMPER_REBOUND_LF_C0]\nMIN=0\nMAX=22\nDEFAULT=11\n"));
        inis.insert("dampers.ini".to_string(), ini::parse("[HEADER]\nENABLE=1\n[FRONT_C0]\nBUMP_SLOW_0=b.lut\nREBOUND_SLOW_0=r0.lut\nREBOUND_SLOW_22=r22.lut\n"));
        let mut data = BTreeMap::new();
        // bump: 4000 N s/m to 60 mm/s, then 1000; rebound 4000 / 8000 by click
        data.insert("b.lut".to_string(), "0|0\n0.06|240\n1|1180\n".to_string());
        data.insert("r0.lut".to_string(), "0|0\n10|40000\n".to_string());
        data.insert("r22.lut".to_string(), "0|0\n10|80000\n".to_string());
        let notes = adapt(&mut inis, &data);
        (inis.remove("suspensions.ini").unwrap(), notes)
    }

    #[test]
    fn a_cosmic_double_wishbone_becomes_ac1s() {
        let (s, notes) = adapted(FRONT);
        assert_eq!(s.get("FRONT", "TYPE"), Some("DWB"));
        assert_eq!(s.nums("FRONT", "WBCAR_TOP_FRONT"), vec![0.3905, 0.1334, 0.0127]);
        assert_eq!(s.nums("FRONT", "WBCAR_TOP_REAR"), vec![0.3905, 0.1080, -0.1588]);
        assert_eq!(s.nums("FRONT", "WBCAR_BOTTOM_REAR"), vec![0.4731, -0.1096, -0.2413]);
        assert_eq!(s.nums("FRONT", "WBTYRE_TOP"), vec![0.1492, 0.1651, -0.0160]);
        assert_eq!(s.nums("FRONT", "WBTYRE_BOTTOM"), vec![0.0476, -0.0953, 0.0064]);
        // the steering arm stays ahead of the axle
        assert_eq!(s.nums("FRONT", "WBTYRE_STEER"), vec![0.0794, -0.0157, 0.1207]);
        // the spring on the arm's inner end: by hand in front view about 0.83
        // of the wheel's travel, 33400 N/m
        let k = s.num("FRONT", "SPRING_RATE").unwrap();
        assert!((31000.0..36500.0).contains(&k), "{k}");
        let mr = (k / 48160.0).sqrt();
        // its preload holds the front near the design pose (sag 34 mm)
        let rod = s.num("FRONT", "ROD_LENGTH").unwrap();
        assert!((rod - mr * 1642.6 / k).abs() < 1e-3 && (0.036..0.046).contains(&rod), "{rod}");
        assert!((s.num("FRONT", "BUMPSTOP_UP").unwrap() - 0.034 / mr).abs() < 1e-3);
        assert!((s.num("FRONT", "BUMPSTOP_DN").unwrap() - 0.025 / mr).abs() < 1e-3);
        // dampers at the wheel, the rebound halfway between its clicks
        let sq = mr * mr;
        assert!((s.num("FRONT", "DAMP_BUMP").unwrap() / sq - 4000.0).abs() < 60.0);
        assert!((s.num("FRONT", "DAMP_FAST_BUMP").unwrap() / sq - 1000.0).abs() < 60.0);
        assert!((s.num("FRONT", "DAMP_FAST_BUMPTHRESHOLD").unwrap() * mr - 0.06).abs() < 1e-3);
        assert!((s.num("FRONT", "DAMP_REBOUND").unwrap() / sq - 6000.0).abs() < 60.0);
        assert!(notes.len() == 1 && notes[0].contains("double wishbone"), "{notes:?}");
    }

    #[test]
    fn a_plain_vertical_spring_on_the_hub_moves_with_the_wheel() {
        // level, parallel arms: the hub goes straight up, so does the spring
        let s = "[FRONT]\nTYPE=COSMIC
DJ0_BODY_A=CHASSIS\nDJ0_BODY_B=HUB_L\nDJ0_POS_A=0.5, 0.1, 0.1\nDJ0_POS_B=0.1, 0.1, 0
DJ1_BODY_A=CHASSIS\nDJ1_BODY_B=HUB_L\nDJ1_POS_A=0.5, 0.1, -0.1\nDJ1_POS_B=0.1, 0.1, 0
DJ2_BODY_A=HUB_L\nDJ2_BODY_B=CHASSIS\nDJ2_POS_A=0.1, -0.1, 0\nDJ2_POS_B=0.5, -0.1, 0.1
DJ3_BODY_A=CHASSIS\nDJ3_BODY_B=HUB_L\nDJ3_POS_A=0.5, -0.1, -0.1\nDJ3_POS_B=0.1, -0.1, 0
STEER_JOINT_0_BODY_A=CHASSIS\nSTEER_JOINT_0_BODY_B=HUB_L\nSTEER_JOINT_0_POS_A=0.5, 0, -0.12\nSTEER_JOINT_0_POS_B=0.1, 0, -0.12
[FRONT_COILOVER_0]\nBODY_A=CHASSIS\nBODY_B=HUB_L\nPOS_A=0.1, 0.5, 0\nPOS_B=0.1, 0.1, 0\nRATE=50000\n";
        let (s, _) = adapted(s);
        assert!((s.num("FRONT", "SPRING_RATE").unwrap() - 50000.0).abs() < 1.0);
        // no preload given: AC1's rest pose stays unknown
        assert_eq!(s.num("FRONT", "ROD_LENGTH"), None);
    }

    #[test]
    fn what_is_not_a_double_wishbone_is_left_alone() {
        // no joints at all, and an AC1 suspension
        let (s, notes) = adapted("[FRONT]\nTYPE=COSMIC\n[REAR]\nTYPE=DWB\nSPRING_RATE=60000\n");
        assert_eq!(s.get("FRONT", "TYPE"), Some("COSMIC"));
        assert_eq!(s.num("REAR", "SPRING_RATE"), Some(60000.0));
        assert!(notes.is_empty());
    }

    #[test]
    fn aero_maps_become_wings_at_the_ride_height() {
        let mut a = ini::parse("[MAP_0]\nMAP_CL_RH=cl.2Dlut ; m2\nMAP_CD_RH=cd.2Dlut\nMAP_BALANCE_RH=bal.2Dlut\nCL_MULT=0.5\nCD_MULT=0.5\nDRAG_OFFSET=0.000, -0.345\n[WING_0]\nNAME=EMPTY\n");
        let text = |f: &str| match f {
            "cl.2Dlut" => Some("\t0.030\t0.040\r\n0.075\t1.140\t1.070\r\n0.085\t1.190\t1.120\r\n".to_string()),
            "cd.2Dlut" => Some("\t0.030\t0.040\n0.075\t1.060\t1.030\n0.085\t1.080\t1.050\n".to_string()),
            "bal.2Dlut" => Some("\t0.030\t0.040\n0.075\t0.470\t0.410\n0.085\t0.510\t0.450\n".to_string()),
            _ => None,
        };
        let notes = aero_maps(&mut a, &text, [0.035, 0.080], 2.3368, 0.384);
        assert_eq!(notes.len(), 1);
        let v = |s: &str, k: &str| ini::lut(a.get(s, k).unwrap())[0].1;
        let (cl, cd, share) = (1.13 * 0.5, 1.055 * 0.5, 0.46);
        assert!((v("WING_MAP_0_FRONT", "LUT_AOA_CL") - cl * share).abs() < 1e-4);
        assert!((v("WING_MAP_0_REAR", "LUT_AOA_CL") - cl * (1.0 - share)).abs() < 1e-4);
        assert!((v("WING_MAP_0_DRAG", "LUT_AOA_CD") - cd).abs() < 1e-4);
        assert!((a.nums("WING_MAP_0_FRONT", "POSITION")[2] - 2.3368 * 0.616).abs() < 1e-3);
        // a car without maps keeps its wings
        let mut b = ini::parse("[WING_0]\nNAME=BODY\n");
        assert!(aero_maps(&mut b, &text, [0.05, 0.05], 2.5, 0.5).is_empty() && b.sections.len() == 1);
    }
}
