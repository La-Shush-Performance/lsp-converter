//! Every path in a `.kspkg` (one per line, as stored), optionally only those
//! containing a substring (case ignored). For checking which of the donor
//! layout's game files a game update moved or renamed (EVO 0.10.0 renamed
//! common_phsx tyres to carry their load index: eco_215_35_18_li84.tyre).
//!
//! cargo run --release --example pkglist -- <package.kspkg> [substring]

use aceconv::io::kspkg::Pkg;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let pkg = Pkg::open(std::path::Path::new(&a[1]))?;
    let f = a.get(2).map(|s| s.to_lowercase()).unwrap_or_default();
    for e in &pkg.entries {
        if f.is_empty() || e.path.to_lowercase().contains(&f) {
            println!("{}", e.path);
        }
    }
    Ok(())
}
