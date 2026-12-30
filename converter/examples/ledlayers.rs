//! Which dash lights the converter sets back behind other display parts
//! (`leds::uncover`), without converting: give each light's node and rpm
//! (`fuel` for a fuel warning).
//!
//! cargo run --release --example ledlayers -- <ac1 car dir> <node>=<rpm|fuel>...

use aceconv::ac1::car::Car;
use aceconv::car::leds::{self, Led, LedKind, LedPlan};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let car = Car::open(std::path::Path::new(&args[0]))?;
    let k = car.kn5()?;
    let mut insts = aceconv::car::geometry::flatten_with(&k, &leds::nodes(&car), &mut Vec::new());
    let leds = args[1..].iter().enumerate().filter_map(|(index, a)| {
        let (node, v) = a.split_once('=')?;
        let what = v.parse().map(|r| LedKind::Rpm(r, None)).unwrap_or(LedKind::Fuel(0.0));
        Some(Led { index, node: node.to_lowercase(), what, colour: [1.0; 3], painted: true, guess: true, lamp: false })
    }).collect();
    for n in leds::uncover(&mut insts, &k.materials, &LedPlan { leds, ..Default::default() }) {
        println!("{n}");
    }
    Ok(())
}
