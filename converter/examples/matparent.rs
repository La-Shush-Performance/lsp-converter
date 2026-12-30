//! What a child `.material` really shows: a material built on another (f20
//! its parent) has only what its f21 (parameters) / f22 (slots) lists mark
//! as its own ({name, 1}); the rest comes from the parent. For every material
//! of a package whose path contains the filter: its parents, what it marks,
//! and (`--diff`) every value of its own the game does not use; `--show`
//! gives the values the game takes instead, one line a material.
//!
//! cargo run --release --example matparent -- <content.kspkg> <package.kspkg> <path filter> [--diff] [--show <name,name...>]

use aceconv::io::kspkg::Pkg;
use aceconv::io::material::{get_prop, get_slot, shown};
use aceconv::io::pb::{Msg, Val};
use std::collections::HashMap;

/// A package with its paths (lower case) indexed.
struct Src<'p>(&'p Pkg, HashMap<String, usize>);

fn read(pkgs: &[Src], p: &str) -> Option<Msg> {
    let want = p.to_lowercase().replace('/', "\\");
    pkgs.iter().find_map(|k| Msg::parse(&k.0.read(&k.0.entries[*k.1.get(&want)?]).ok()?).ok())
}

fn val(m: &Msg, n: &str) -> Option<Vec<f32>> {
    let p = m.subs(4).into_iter().find(|s| s.str(1).as_deref() == Some(n))?;
    let v = p.sub(2).unwrap_or_default();
    let k = (2..=4usize).find(|k| v.sub(*k as u32).is_some()).unwrap_or(1);
    get_prop(m, n, k)
}

fn marks(m: &Msg, f: u32) -> Vec<String> {
    m.subs(f).iter().filter(|s| s.varint(2) == Some(1)).filter_map(|s| s.str(1)).collect()
}

/// (value, slot) as the game takes them, following the parents.
fn shown_prop(chain: &[Msg], n: &str) -> Option<Vec<f32>> {
    let mut one = Msg::default();
    one.push(4, Val::Msg(shown(chain, 4, n)?));
    val(&one, n)
}

fn shown_slot(chain: &[Msg], n: &str) -> Option<String> {
    let mut one = Msg::default();
    one.push(5, Val::Msg(shown(chain, 5, n)?));
    get_slot(&one, n)
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let content = Pkg::open(std::path::Path::new(&a[0]))?;
    let own = Pkg::open(std::path::Path::new(&a[1]))?;
    let filt = a[2].to_lowercase();
    let diff = a.iter().any(|x| x == "--diff");
    let index = |k: &Pkg| k.entries.iter().enumerate().map(|(i, e)| (e.path.to_lowercase(), i)).collect();
    let show: Vec<String> = a.iter().position(|x| x == "--show").and_then(|i| a.get(i + 1)).map(|s| s.split(',').map(String::from).collect()).unwrap_or_default();
    let pk = [Src(&own, index(&own)), Src(&content, index(&content))];
    for e in own.entries.iter().filter(|e| { let p = e.path.to_lowercase(); p.ends_with(".material") && p.contains(&filt) }) {
        let Ok(m) = Msg::parse(&own.read(e)?) else { continue };
        let mut chain = vec![m];
        let mut names = Vec::new();
        while let Some(p) = chain.last().and_then(|m| m.str(20)).filter(|p| !p.is_empty()) {
            let Some(q) = read(&pk, &p) else { names.push(format!("{p} (NOT FOUND)")); break };
            names.push(p);
            chain.push(q);
            if chain.len() > 8 { break }
        }
        if !show.is_empty() {
            let v: Vec<String> = show.iter().map(|n| match shown_prop(&chain, n) {
                Some(v) => format!("{n}={}", v.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join(",")),
                None => format!("{n}={}", shown_slot(&chain, n).unwrap_or_else(|| "-".into())),
            }).collect();
            println!("{}\t{}\t{}", e.path, chain[0].str(1).unwrap_or_default(), v.join("\t"));
            continue;
        }
        println!("{} [{}] <- {} | marks {:?} {:?}", e.path, chain[0].str(1).unwrap_or_default(), if names.is_empty() { "alone".into() } else { names.join(" <- ") }, marks(&chain[0], 21), marks(&chain[0], 22));
        if !diff || chain.len() < 2 { continue }
        for s in chain[0].subs(4) {
            let Some(n) = s.str(1) else { continue };
            let (own, shown) = (val(&chain[0], &n), shown_prop(&chain, &n));
            if own != shown { println!("    {n}: written {own:?}, shown {shown:?}") }
        }
        for s in chain[0].subs(5) {
            let Some(n) = s.str(1) else { continue };
            let (own, shown) = (get_slot(&chain[0], &n), shown_slot(&chain, &n));
            if own != shown { println!("    {n}: written {own:?}, shown {shown:?}") }
        }
        let last = chain.last().unwrap();
        for (f, k) in [(4, "param"), (5, "slot")] {
            let have: Vec<String> = chain[0].subs(f).iter().filter_map(|s| s.str(1)).collect();
            let gone: Vec<String> = last.subs(f).iter().filter_map(|s| s.str(1)).filter(|n| !have.contains(n)).collect();
            if !gone.is_empty() { println!("    only the parent has {k}: {gone:?}") }
        }
    }
    Ok(())
}
