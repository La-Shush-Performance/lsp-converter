//! `.material` editing (stock layout, read off content.kspkg):
//!
//! - f1: shader name (`UberVehicleMaterial`, ...);
//! - f4 (repeated): property {f1 name, f2 value};
//!   value = {f1: f32} for a scalar, {f2|f3|f4: {f1..fN: f32}} for a vector
//!   of 2..4 components. Proto3: zero components are left out, so a zero
//!   scalar or an all-zero vector is an empty value message;
//! - f5 (repeated): texture slot {f1 name, f2 {f2: texture path}}, an empty
//!   f2 for an unused slot.

use super::pb::{Msg, Val};

fn named(m: &Msg, field: u32, name: &str) -> Option<usize> {
    m.fields.iter().position(|f| {
        f.num == field
            && match &f.val {
                Val::Bytes(b) => Msg::parse(b).ok().and_then(|s| s.str(1)).as_deref() == Some(name),
                Val::Msg(s) => s.str(1).as_deref() == Some(name),
                _ => false,
            }
    })
}

/// The value message for `v` (1..=4 components).
pub fn value(v: &[f32]) -> Msg {
    let mut out = Msg::default();
    match v.len() {
        0 => {}
        1 => {
            if v[0] != 0.0 {
                out.set_f32(1, v[0]);
            }
        }
        n => {
            let mut c = Msg::default();
            for (i, x) in v.iter().enumerate().take(4) {
                if *x != 0.0 {
                    c.set_f32(i as u32 + 1, *x);
                }
            }
            out.set(n.min(4) as u32, Val::Msg(c));
        }
    }
    out
}

/// A property's components (`n` = expected count; missing ones are 0).
pub fn get_prop(m: &Msg, name: &str, n: usize) -> Option<Vec<f32>> {
    let i = named(m, 4, name)?;
    let p = match &m.fields[i].val {
        Val::Bytes(b) => Msg::parse(b).ok()?,
        Val::Msg(s) => s.clone(),
        _ => return None,
    };
    let v = p.sub(2).unwrap_or_default();
    if n <= 1 {
        return Some(vec![v.f32(1).unwrap_or(0.0)]);
    }
    let c = v.sub(n.min(4) as u32).unwrap_or_default();
    Some((1..=n as u32).map(|k| c.f32(k).unwrap_or(0.0)).collect())
}

/// Set (or add) property `name` to `v`.
pub fn set_prop(m: &mut Msg, name: &str, v: &[f32]) {
    let mut p = Msg::default();
    p.set_str(1, name);
    p.set(2, Val::Msg(value(v)));
    match named(m, 4, name) {
        Some(i) => m.fields[i].val = Val::Msg(p),
        None => m.push(4, Val::Msg(p)),
    }
}

/// Point texture slot `name` at `path` ("" = unused).
pub fn set_slot(m: &mut Msg, name: &str, path: &str) {
    let mut s = Msg::default();
    s.set_str(1, name);
    let mut t = Msg::default();
    if !path.is_empty() {
        t.set_str(2, path);
    }
    s.set(2, Val::Msg(t));
    match named(m, 5, name) {
        Some(i) => m.fields[i].val = Val::Msg(s),
        None => m.push(5, Val::Msg(s)),
    }
}

/// The texture a slot points at, if any.
pub fn get_slot(m: &Msg, name: &str) -> Option<String> {
    let i = named(m, 5, name)?;
    let s = match &m.fields[i].val {
        Val::Bytes(b) => Msg::parse(b).ok()?,
        Val::Msg(s) => s.clone(),
        _ => return None,
    };
    s.sub(2).and_then(|t| t.str(2)).filter(|p| !p.is_empty())
}

/// Whether a child material (f20 its parent) marks `name` as its own, in
/// f21 (parameters) or f22 (texture slots): {name, 1}. What it does not mark
/// it holds in vain, the game takes the parent's.
pub fn is_own(m: &Msg, list: u32, name: &str) -> bool {
    m.subs(list).iter().any(|s| s.str(1).as_deref() == Some(name) && s.varint(2) == Some(1))
}

/// Mark parameter `name` of a child material as its own.
pub fn own_prop(m: &mut Msg, name: &str) {
    if m.str(20).is_none() {
        return;
    }
    let mut p = Msg::default();
    p.set_str(1, name);
    p.set_varint(2, 1);
    match named(m, 21, name) {
        Some(i) => m.fields[i].val = Val::Msg(p),
        None => m.push(21, Val::Msg(p)),
    }
}

/// A material and the ones it is built on (f20), itself first.
pub fn chain(m: Msg, read: impl Fn(&str) -> Option<Msg>) -> Vec<Msg> {
    let mut out = vec![m];
    while let Some(p) = out.last().and_then(|m| m.str(20)).filter(|p| !p.is_empty() && out.len() < 8).and_then(|p| read(&p)) {
        out.push(p);
    }
    out
}

/// The parameter (f4) or slot (f5) `name` as the game takes it from `chain`.
pub fn shown(chain: &[Msg], field: u32, name: &str) -> Option<Msg> {
    let (last, first) = chain.split_last()?;
    let from = first.iter().find(|m| is_own(m, field + 17, name)).unwrap_or(last);
    from.subs(field).into_iter().find(|s| s.str(1).as_deref() == Some(name))
}

/// The first of `chain` with every value as the game takes it: a stock child
/// keeps stale ones of its own (the Abarth's EXT_WINDOWS holds a lighter tint
/// than the common one it shows). Its parent and its marks stay.
pub fn filled(chain: &[Msg]) -> Msg {
    let mut m = chain[0].clone();
    for field in [4, 5] {
        for n in chain.iter().flat_map(|c| c.subs(field)).filter_map(|s| s.str(1)).collect::<std::collections::BTreeSet<_>>() {
            let Some(v) = shown(chain, field, &n) else { continue };
            match named(&m, field, &n) {
                Some(i) => m.fields[i].val = Val::Msg(v),
                None => m.push(field, Val::Msg(v)),
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_shows_its_parents_values_but_its_own_marks() {
        let mut parent = Msg::default();
        set_prop(&mut parent, "Basecolor", &[0.24, 0.29, 0.3, 0.2]);
        set_prop(&mut parent, "OpacityOverride", &[0.3]);
        set_slot(&mut parent, "Dirt", "common\\dirt.texture");
        let mut child = Msg::default();
        child.set_str(20, "parent");
        set_prop(&mut child, "Basecolor", &[0.35, 0.42, 0.44, 0.2]);
        set_prop(&mut child, "OpacityOverride", &[0.85]);
        own_prop(&mut child, "OpacityOverride");
        let c = chain(child, |p| (p == "parent").then(|| parent.clone()));
        assert_eq!(c.len(), 2);
        let f = filled(&c);
        assert_eq!(get_prop(&f, "Basecolor", 4).unwrap(), [0.24, 0.29, 0.3, 0.2]);
        assert_eq!(get_prop(&f, "OpacityOverride", 1).unwrap(), [0.85]);
        assert_eq!(get_slot(&f, "Dirt").as_deref(), Some("common\\dirt.texture"));
        assert!(is_own(&f, 21, "OpacityOverride") && !is_own(&f, 21, "Basecolor"));
        // one that stands alone has nothing to mark
        let mut alone = Msg::default();
        own_prop(&mut alone, "Basecolor");
        assert!(alone.subs(21).is_empty());
    }

    #[test]
    fn stock_encodings() {
        // Splatmap_Constant = (1, 0, 0, 0) as stored by a stock material
        assert_eq!(value(&[1.0, 0.0, 0.0, 0.0]).encode(), b"\x22\x05\x0d\x00\x00\x80\x3f");
        assert!(value(&[0.0]).encode().is_empty());
        let mut m = Msg::default();
        set_prop(&mut m, "Base_Basecolor", &[0.5, 0.25, 0.0, 1.0]);
        set_prop(&mut m, "Reflectance", &[0.5]);
        set_slot(&mut m, "txDiffuse", "content\\cars\\x\\a.texture");
        let m = Msg::parse(&m.encode()).unwrap();
        assert_eq!(get_prop(&m, "Base_Basecolor", 4).unwrap(), vec![0.5, 0.25, 0.0, 1.0]);
        assert_eq!(get_prop(&m, "Reflectance", 1).unwrap(), vec![0.5]);
        assert_eq!(get_slot(&m, "txDiffuse").as_deref(), Some("content\\cars\\x\\a.texture"));
    }
}
