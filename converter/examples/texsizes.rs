//! The sizes of the paged textures in packages: `texsizes <pkg>...` prints,
//! per package and format, how many there are, how many have a side that is
//! not a multiple of 4 or not a power of two, and the smallest and largest
//! side; then every texture with a side that is not a multiple of 4 (first
//! 40 of a package). Windows 10 refuses a block-compressed texture whose
//! size is not whole blocks (CreateReservedResource 0x80070057, a crash).

use aceconv::io::kspkg::Pkg;
use aceconv::io::pb::Msg;
use std::collections::BTreeMap;

fn main() {
    println!("package\tformat\tcount\tnot_x4\tnot_pow2\tmin_side\tmax_side\tmips_not_full");
    let mut odd = Vec::new();
    for p in std::env::args().skip(1) {
        let Ok(pkg) = Pkg::open(std::path::Path::new(&p)) else {
            eprintln!("cannot open {p}");
            continue;
        };
        let car = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
        let mut t: BTreeMap<u64, [u64; 6]> = BTreeMap::new();
        let mut listed = 0;
        for en in pkg.entries.iter().filter(|e| e.path.to_lowercase().ends_with(".texture")) {
            let Some(h) = pkg.read(en).ok().and_then(|b| Msg::parse(&b).ok()) else { continue };
            if h.sub(12).is_none() {
                continue;
            }
            let (w, hh, mips, f) = (h.varint(1).unwrap_or(0), h.varint(2).unwrap_or(0), h.varint(3).unwrap_or(0), h.varint(4).unwrap_or(0));
            let e = t.entry(f).or_insert([0, 0, 0, u64::MAX, 0, 0]);
            e[0] += 1;
            let bad = w % 4 != 0 || hh % 4 != 0;
            e[1] += bad as u64;
            e[2] += (!w.is_power_of_two() || !hh.is_power_of_two()) as u64;
            e[3] = e[3].min(w.min(hh));
            e[4] = e[4].max(w.max(hh));
            e[5] += (mips != 64 - w.max(hh).max(1).leading_zeros() as u64) as u64;
            if bad && listed < 40 {
                listed += 1;
                odd.push(format!("{car}\t{}\t{w}x{hh}\tformat {f}\tmips {mips}", en.path));
            }
        }
        for (f, e) in t {
            println!("{car}\t{f}\t{}\t{}\t{}\t{}\t{}\t{}", e[0], e[1], e[2], e[3], e[4], e[5]);
        }
    }
    println!();
    for o in odd {
        println!("{o}");
    }
}
