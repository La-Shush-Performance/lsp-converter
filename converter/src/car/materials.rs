//! AC1 kn5 materials -> EVO `.material` files and textures.
//!
//! # Kinds (which section family a part goes to; ours)
//!
//! From AC1 shader semantics and names: car paint (`ksPerPixelMultiMap_damage_dirt`,
//! or a material whose diffuse an AC1 skin replaces and whose name says
//! paint / skin / body), glass (alpha-blended reflective / `ksWindscreen`
//! glass), lamps (meshes `lights.ini` names with a real colour, outside the
//! cockpit and not a needle / gauge part), mirrors (`mirrors.ini`), brake
//! discs (`ksBrakeDisc`), tyres / rims / rim blur (the wheel stage), emissive
//! cockpit parts (`ksEmissive` set) and everything else ("generic").
//!
//! # PBR values (ours, literature-based)
//!
//! - roughness from the Blinn-Phong exponent n: GGX alpha = sqrt(2 / (n + 2))
//!   (the usual Blinn-Phong <-> Beckmann / GGX correspondence, Walter et al.
//!   2007), perceptual roughness = sqrt(alpha); a weak `ksSpecular` (under
//!   0.5) moves it up to half way towards 1; `txMaps` (multimap) G scales the
//!   exponent and R the specular per texel, baked into a roughness map
//!   (stock: a roughness map replaces the scalar);
//! - metalness from the Fresnel F0 AC1 calls `fresnelC`: dielectrics are
//!   about 0.04, metals 0.5 and up; smoothstep 0.15..0.5, raised for names
//!   that say chrome / metal;
//! - base colour: the diffuse map; (ksDiffuse + ksAmbient) under 0.6 darkens
//!   it proportionally (AC1's way of making a part darker); a missing or
//!   near-black diffuse map gives a neutral 0.18 grey;
//! - alpha-tested / alpha-blended non-glass parts: blendMode 2 with the
//!   diffuse alpha as opacity map, as stock decals do;
//! - everything is clamped into the range stock car materials of the same
//!   shader use (measured over the extracted stock cars: UberVehicleMaterial
//!   Base_Roughness p10..p90 0.15..0.65, Base_Reflectance 0.5, VehicleGlass
//!   Basecolor alpha 0.24..0.72).

use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ac1::kn5::{Kn5, Material};
use crate::files::Files;
use crate::io::material::{set_prop, set_slot};
use crate::io::pb::Msg;
use crate::io::texture::{self, Fmt, Image};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Paint,
    Glass,
    Lamp,
    Mirror,
    Emissive,
    Disc,
    Tyre,
    RimBlur,
    Rim,
    Generic,
    /// a shift light / dash LED (car functions stage: VehicleLed + LedMask)
    Led,
    /// a clear lamp lens (glass over a lamp that lights.ini does not name):
    /// stock EXT_LIGHTS_GLASS*, VehicleGlass with the lamp-lens parameters
    LampGlass,
    /// gauge / instrument glass inside the cockpit: stock INT_GLASS
    GaugeGlass,
    /// the print on an AC1 window (sun strip, logo): the window texture's
    /// opaque texels as a cut-out over the glass, stock EXT_BANNER
    Banner,
}

/// Window texels at or above this alpha are print, not glass (AC1 glass
/// alpha is its coverage: 0.2..0.5 on clear and tinted windows, 1 where a
/// sun strip or logo is painted on).
pub const PRINT_ALPHA: f32 = 0.75;

/// Whether an AC1 window texture carries a print: some texels opaque
/// (alpha >= PRINT_ALPHA) among see-through ones. La Shush Momentum Ice's
/// window.dds is glass of alpha 70/255 with a black banner and the
/// La Shush logo at 255; EXT_WINDOWS (one flat tint) dropped them.
/// Under 0.2% opaque is edge noise; over 60% is not glass with a print.
pub fn window_print(img: &Image) -> bool {
    let cut = (PRINT_ALPHA * 255.0) as u8;
    let step = ((img.w * img.h) as usize / 262144).max(1);
    let (mut opaque, mut n) = (0usize, 0usize);
    for p in img.px.chunks_exact(4).step_by(step) {
        n += 1;
        if p[3] >= cut {
            opaque += 1;
        }
    }
    let f = opaque as f64 / n.max(1) as f64;
    (0.002..0.6).contains(&f)
}

/// The stock batch slots of a rim / rim-blur mesh. The game's car renderer
/// looks these up by exact batch name (EXT_RIM, EXT_RIM_BLUR,
/// EXT_RIM_BLUR_STATIC are dereferenced without a null check; the decals
/// are optional). Every stock rim / blur batch uses VehicleRim: the rim
/// with InverseVelocity (shown at rest, fading out with wheel speed), the
/// blur set with Velocity (hidden at rest, fading in), EXT_RIM_BLUR alpha
/// blended (UseBlend 1, blendMode 1), EXT_RIM_BLUR_STATIC opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RimSlot {
    Rim,
    Decal,
    Blur,
    BlurStatic,
    DecalBlur,
}

impl RimSlot {
    pub fn batch(self) -> &'static str {
        match self {
            RimSlot::Rim => "EXT_RIM",
            RimSlot::Decal => "EXT_RIM_DECAL",
            RimSlot::Blur => "EXT_RIM_BLUR",
            RimSlot::BlurStatic => "EXT_RIM_BLUR_STATIC",
            RimSlot::DecalBlur => "EXT_RIM_DECAL_BLUR",
        }
    }
}

/// Name lists from the AC1 data that decide kinds.
#[derive(Default)]
pub struct Hints {
    /// lower-case mesh names of lights.ini lamps with a real colour
    pub lamps: HashSet<String>,
    /// lower-case mesh names of mirrors.ini
    pub mirrors: HashSet<String>,
    /// lower-case texture names some skin replaces
    pub skin_textures: HashSet<String>,
    /// car functions (lights / LEDs): lower-case node -> section tag, so
    /// parts with different functions get sections of their own
    pub groups: HashMap<String, String>,
    /// lower-case cockpit node names that are LEDs
    pub leds: HashSet<String>,
    /// lower-case cockpit node names lit as dash backlights
    pub backlights: HashSet<String>,
    /// lower-case node names left out of the car (AC1-only effects such as
    /// fake light cones)
    pub drop: HashSet<String>,
    /// lower-case instance paths that are car parts (`inserts::assign`):
    /// out of the body, in meshes of their own
    pub parts: HashSet<String>,
    /// lower-case material names taken as the paint when no material is
    /// car paint by the usual rule (see paint_fallback)
    pub paint: HashSet<String>,
    /// lower-case exterior material names see-through by their texture
    /// (`panes::find`): true = window glass, false = a tinted lens
    pub tinted: HashMap<String, bool>,
    /// lower-case cockpit node names the size of a window (`panes::find`)
    pub panes: HashSet<String>,
    /// lower-case node names, outside the cockpit by the mod's tree, of the
    /// clear covers over the gauges (`panes::find`)
    pub gauges: HashSet<String>,
    /// the driver's eye (car.ini DRIVEREYES) in EVO axes, for `panes::find`
    pub eye: Option<[f64; 3]>,
}

fn re(p: &str) -> regex::Regex {
    regex::Regex::new(p).unwrap()
}

impl Hints {
    pub fn from_data(lights: &crate::ac1::ini::Ini, mirrors: &crate::ac1::ini::Ini, skin_textures: HashSet<String>) -> Hints {
        let dash = re(r"(?i)(needle|arrow|gauge|dash|cockpit|display|digit|led|rpm|speedo|lcd|interior|int_)");
        let mut lamps = HashSet::new();
        for (sec, kv) in lights.sections.iter() {
            if !(sec.starts_with("LIGHT_") || sec.starts_with("BRAKE_")) {
                continue;
            }
            let Some(name) = kv.get("NAME") else { continue };
            let col = kv.get("COLOR").map(|c| crate::ac1::ini::nums_of(c)).unwrap_or_default();
            let lit = col.iter().any(|v| *v > 0.05);
            if lit && !dash.is_match(name) {
                lamps.insert(name.to_lowercase());
            }
        }
        let mirrors = mirrors.sections.iter().filter(|(s, _)| s.starts_with("MIRROR")).filter_map(|(_, kv)| kv.get("NAME")).map(|n| n.to_lowercase()).collect();
        Hints { lamps, mirrors, skin_textures, ..Default::default() }
    }
}

/// The paint of a car with no car-paint material by the usual rule (a
/// damage_dirt shader, or a skin-replaced texture with a body-like name):
/// mods that bake one livery into the body texture and use a plain shader,
/// e.g. `redbull_paint` on ksPerPixelMultiMap. Without a paint section EVO
/// has nothing to put paint and liveries on and the car fails the check.
/// Takes opaque exterior materials whose NAME says paint / livery / body,
/// and those whose txDetail a skin replaces: AC1 multimaps colour the body
/// through the detail layer (Street Car Pack R32's CAR_SHDR_001 on a shared
/// AO texture, each skin its own metal_detail.dds). "int_" only counts at a
/// word start: Carpaint_Color holds it ("carpa-int_color"), which left the
/// dthwsh RX-7, S14 and S15s with no paint (overnight check 3 Nov).
pub fn paint_fallback(mats: &[Material], h: &Hints) -> HashSet<String> {
    let body = re(r"(paint|skin|body|chassis|livery|carpaint|coach)");
    let usual = mats.iter().any(|m| {
        let tex = m.texture("txDiffuse").map(|t| t.to_lowercase()).unwrap_or_default();
        m.shader.to_lowercase().contains("damage_dirt") || (h.skin_textures.contains(&tex) && body.is_match(&m.name.to_lowercase()))
    });
    if usual {
        return HashSet::new();
    }
    let not_body = re(r"((^|[^a-z])int_|interior|cockpit|glass|window|tyre|tire|rim|wheel|disc|light|lamp|driver|helmet|suit|glove|decal|number|logo)");
    let named = re(r"(paint|livery|carpaint|bodywork|body|coach)");
    let opaque_ext = |m: &&Material| {
        let sh = m.shader.to_lowercase();
        m.blend_mode == 0 && !m.alpha_tested && !not_body.is_match(&m.name.to_lowercase())
            && !(sh.contains("tyre") || sh.contains("glass") || sh.contains("windscreen"))
    };
    // both: the R32's only body-named material is its BBS rims' bbs_lm_paint.
    // nstyle S15 Missile also details its engine bay, bolts and piping with
    // skin textures: those stay unpainted
    let mechanical = re(r"(engin|bolt|pip|valve|exhaust|susp|caliper|spring|metal|alumin|chrome|shit)");
    mats.iter().filter(opaque_ext).filter(|m| {
        let n = m.name.to_lowercase();
        named.is_match(&n) || (m.shader.to_lowercase().contains("multimap") && !mechanical.is_match(&n)
            && m.texture("txDetail").is_some_and(|t| h.skin_textures.contains(&t.to_lowercase())))
    }).map(|m| m.name.to_lowercase()).collect()
}

/// CSP's detail tiling: a `[Material_*]` section of the car's CSP config
/// with `Materials = ...` and `DetailScale = n` draws those materials'
/// txDetail at n instead of the kn5's detailUVMultiplier (a section that
/// names a texture file of its own, `DetailNormalTexture = x.dds`, tiles that
/// one instead and is left alone). La Shush Street's EXT_Mechanics carries
/// an iridescent detail_engine.dds at 10 in the kn5 and 700 in CSP, where
/// it blends to a plain grey. Returns
/// "material n" for each change.
pub fn csp_detail_scale(mats: &mut [Material], secs: &[crate::car::fx::CspSection]) -> Vec<String> {
    let mut out = Vec::new();
    for s in secs.iter().filter(|s| s.name.to_lowercase().starts_with("material_")) {
        if s.get("DetailNormalTexture").is_some_and(|v| v.contains('.')) || s.get("DetailTexture").is_some_and(|v| v.contains('.')) {
            continue;
        }
        let (Some(names), Some(scale)) = (s.get("Materials"), s.get("DetailScale").and_then(|v| v.trim().parse::<f32>().ok())) else { continue };
        if scale <= 0.0 {
            continue;
        }
        for n in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            for m in mats.iter_mut().filter(|m| m.name.eq_ignore_ascii_case(n) && m.texture("txDetail").is_some()) {
                match m.props.iter_mut().find(|(k, _)| k == "detailUVMultiplier") {
                    Some((_, p)) if p.value != scale => p.value = scale,
                    Some(_) => continue,
                    None => m.props.push(("detailUVMultiplier".into(), crate::ac1::kn5::Prop { value: scale, v2: [scale; 2], v3: [scale; 3], v4: [scale; 4] })),
                }
                out.push(format!("{} {scale}", m.name));
            }
        }
    }
    out
}

/// CSP's carbon: a `[Material_Carbon]` section (CSP's template, extending
/// Material_InteriorPBR) draws its materials as CSP's own carbon weave with
/// a clear coat, the diffuse only shading it. La Shush Street's EXT_Carbon
/// and EXT_Plastic (wing, rear cover, skirts, quarter panels) came out flat
/// dark paint without it. Marks those materials with the weave's tiling
/// (`DetailScale`, else the template's 420) as `CSP_CARBON` for
/// `apply_carbon`. Returns "material n" for each one.
pub fn csp_carbon(mats: &mut [Material], secs: &[crate::car::fx::CspSection]) -> Vec<String> {
    let mut out = Vec::new();
    for s in secs.iter().filter(|s| s.name.to_lowercase().starts_with("material_carbon")) {
        let Some(names) = s.get("Materials") else { continue };
        let scale = s.get("DetailScale").and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v > 0.0).unwrap_or(420.0);
        for n in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            for m in mats.iter_mut().filter(|m| m.name.eq_ignore_ascii_case(n)) {
                m.props.retain(|(k, _)| k != CSP_CARBON);
                m.props.push((CSP_CARBON.into(), crate::ac1::kn5::Prop { value: scale, v2: [scale; 2], v3: [scale; 3], v4: [scale; 4] }));
                out.push(format!("{} {scale}", m.name));
            }
        }
    }
    out
}

/// The property `csp_carbon` marks a material with (ours, not AC1's).
pub const CSP_CARBON: &str = "aceconv_cspCarbon";

/// Lay EVO's stock carbon as the Red layer over the whole surface (constant
/// splat), its tiling `scale`. The values are ks_audi_r8_lms_gt2's
/// ext_mech_carbon: near-black colour, Kunos's twill normal (0.3) and
/// anisotropy (0.4) maps, roughness 0.45, metalness 0.3, clear coat 0.6 at
/// roughness 0.3, each replacing the base's. `own`: the AC1 material's
/// carbon detail as the colour map and its detail normal (CSP's template
/// blend, 1) in place of Kunos's flat 0.045 and twill: the Street's
/// carbon_fiber2.dds is two near-black shades (0.005 / 0.02 linear), and
/// the flat colour under metalness 0.3 read light brown-grey in game. The
/// twill's anisotropy goes with the twill normal only (its weave does not
/// line up with another texture's).
pub fn apply_carbon(s: &mut Msg, scale: f32, own: Option<(&str, Option<&str>)>) {
    const TWILL: &str = "content\\cars\\common_assets\\textures\\carbon\\T_CarbonFiber_Twill";
    setp(s, "Red_Enable", &[1.0]);
    setp(s, "Splatmap_UseConstant", &[1.0]);
    setp(s, "Splatmap_Constant", &[1.0, 0.0, 0.0, 0.0]);
    for (a, v) in [("BaseColor", None), ("Metalness", Some(0.3)), ("Roughness", Some(0.45)), ("Reflectance", Some(0.5)), ("ClearCoat", Some(0.6)), ("ClearCoatRoughness", Some(0.3)), ("Anisotropy", Some(0.4))] {
        setp(s, &format!("RedOverrideReplace_{a}"), &[1.0]);
        setp(s, &format!("RedOverrideMultiply_{a}"), &[0.0]);
        if let Some(v) = v {
            setp(s, &format!("Red_{a}"), &[v]);
        }
    }
    setp(s, "RedOverrideCombine_Normal", &[1.0]);
    setp(s, "Red_HasNormalMap", &[1.0]);
    match own {
        Some((colour, normal)) => {
            setp(s, "Red_Basecolor", &[1.0, 1.0, 1.0, 0.0]);
            setp(s, "Red_HasBaseColorMap", &[1.0]);
            set_slot(s, "Red_BaseColorMap", colour);
            setp(s, "Red_HasNormalMap", &[normal.is_some() as u8 as f32]);
            setp(s, "Red_NormalScale", &[1.0]);
            set_slot(s, "Red_NormalMap", normal.unwrap_or(""));
            setp(s, "Red_Anisotropy", &[0.0]);
            setp(s, "Red_HasAnisotropyMap", &[0.0]);
            set_slot(s, "Red_AnisotropyMap", "");
        }
        None => {
            setp(s, "Red_Basecolor", &[0.045186203, 0.045186203, 0.045186203, 0.0]);
            setp(s, "Red_HasBaseColorMap", &[0.0]);
            setp(s, "Red_NormalScale", &[0.3]);
            set_slot(s, "Red_NormalMap", &format!("{TWILL}_N.texture"));
            setp(s, "Red_HasAnisotropyMap", &[1.0]);
            set_slot(s, "Red_AnisotropyMap", &format!("{TWILL}_AN.texture"));
        }
    }
    setp(s, "Red_UVscale", &[scale, scale]);
}

/// The slot whose alpha says how much of a material shows. AC1's pixel
/// shaders (system\shaders\win, disassembled 30 Dec 2026) write the colour
/// picture's alpha, but these the normal map's: La Shush Street's spinning
/// wheels (ksPerPixelNM, a black picture of alpha 1, a bump map of mean alpha
/// 0.43) came out as solid plates over the brake discs. ksPerPixelNM_UV2
/// reads it at the second UV set, which the converter does not carry.
pub fn opacity_slot(m: &Material) -> &'static str {
    let sh = m.shader.to_lowercase();
    let from_normal = matches!(sh.as_str(), "ksperpixelnm" | "ksperpixelmultimap_at" | "ksperpixelmultimap_at_nmdetail");
    if from_normal && m.texture("txNormal").is_some_and(|t| !t.is_empty()) { "txNormal" } else { "txDiffuse" }
}

/// A picture's colours with another's alpha, as fine as the finer of the
/// two, each at its nearest texel.
fn with_alpha(img: &Image, a: &Image) -> Image {
    let (w, h) = (img.w.max(a.w), img.h.max(a.h));
    let at = |i: &Image, x: u32, y: u32| ((y as u64 * i.h as u64 / h as u64) as usize * i.w as usize + (x as u64 * i.w as u64 / w as u64) as usize) * 4;
    let px = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| {
        let c = at(img, x, y);
        [img.px[c], img.px[c + 1], img.px[c + 2], a.px[at(a, x, y) + 3]]
    }).collect();
    Image { w, h, px }
}

/// Materials AC1 never draws: alpha-tested, and the alpha it cuts by (under
/// every skin, else the kn5's own) stays below the cut everywhere
/// (ksAlphaRef, at least 0.03). Blended ones stay: clear glass of alpha 0
/// still draws its reflection. Their meshes are left out of the
/// car. La Shush Street's OLD_MAN_LEMON_YELLOW centre stripes carry a 4x4
/// skin texture of alpha 0; as an EVO cut-out (opacity map, blendMode 2, as
/// stock stickers) they still showed as grey stripes over the livery.
pub fn invisible(t: &Tex, mats: &[Material], skins: &[std::path::PathBuf]) -> HashSet<String> {
    mats.iter().filter(|m| m.alpha_tested).filter(|m| {
        let Some(d) = m.texture(opacity_slot(m)) else { return false };
        let cut = (prop(m, "ksAlphaRef").unwrap_or(0.0).max(0.03) * 255.0) as u8;
        let dirs: Vec<Option<&Path>> = if skins.is_empty() { vec![None] } else { skins.iter().map(|s| Some(s.as_path())).collect() };
        dirs.iter().all(|s| t.image(d, *s).is_some_and(|(img, _, _)| img.px.chunks_exact(4).all(|c| c[3] < cut)))
    }).map(|m| m.name.to_lowercase()).collect()
}

/// A brake disc by name: disc / disk / rotor in the material or node name,
/// or brake (freno, bremse, frein) in the material name. The node name alone
/// does not count for "brake": AC1 wheels name whole rim nodes RIM_xx_brake.
pub fn disc_like(m: &Material, node: &str) -> bool {
    let name = m.name.to_lowercase();
    let both = format!("{name} {}", node.to_lowercase());
    re(r"(disc|disk|rotor)").is_match(&both) || re(r"(brake|freno|bremse|frein)").is_match(&name)
}

/// The kind of one placed mesh (`inst` facts: node name, wheel / cockpit position).
pub fn kind_of(m: &Material, node: &str, under_wheel: bool, blur: bool, cockpit: bool, h: &Hints) -> Kind {
    let name = m.name.to_lowercase();
    let node_l = node.to_lowercase();
    let sh = m.shader.to_lowercase();
    let both = format!("{name} {node_l}");
    if h.mirrors.contains(&node_l) {
        return Kind::Mirror;
    }
    if !under_wheel && h.gauges.contains(&node_l) {
        return Kind::GaugeGlass;
    }
    if under_wheel {
        if sh.contains("tyre") || sh.contains("tire") || re(r"(tyre|tire)").is_match(&both) && !blur {
            return Kind::Tyre;
        }
        if sh.contains("brakedisc") || disc_like(m, node) {
            return Kind::Disc;
        }
        if blur || both.contains("blur") {
            return Kind::RimBlur;
        }
        return Kind::Rim;
    }
    if sh.contains("brakedisc") {
        return Kind::Disc;
    }
    if !cockpit && h.lamps.contains(&node_l) {
        return Kind::Lamp;
    }
    if cockpit && h.leds.contains(&node_l) {
        return Kind::Led;
    }
    let tinted = if cockpit { None } else { h.tinted.get(&name).copied() };
    let pane = cockpit && h.panes.contains(&node_l);
    let glassy = sh.contains("windscreen") || sh.contains("glass") || tinted.is_some() || pane
        || (m.blend_mode == 1 && (sh.contains("reflection") || sh.contains("perpixel")) && re(r"(glas|window|windscreen|windsh\w*ld|vetr[oi]|cristal|screen|plexi|lexan|finestr|scheibe|vitre)").is_match(&both));
    if glassy && !sh.contains("broken") {
        let gauge = re(r"(dash|gauge|instrument|cluster|speedo|tacho|clock|meter|dial)").is_match(&both);
        let window = !gauge && (re(r"(window|windsh\w*ld|windscreen|screen|vetr[oi]|cristal|scheibe|vitre|finestr|plexi|lexan)").is_match(&both) || sh.contains("windscreen") || pane || tinted == Some(true));
        // cockpit glass that is not a window: the instrument glass (stock INT_GLASS)
        if cockpit && !window {
            return Kind::GaugeGlass;
        }
        if tinted == Some(false) && !window {
            return Kind::LampGlass;
        }
        // a clear lens over a lamp (stock EXT_LIGHTS_GLASS*), not a window
        if !cockpit && !window && re(r"(light|lamp|lght|indicator|blinker|brake|head|tail|fog|reverse|lens|signal|turn|beam|fanal|faro|luce|feu|clign|bulb|reflector)").is_match(&both) {
            return Kind::LampGlass;
        }
        return Kind::Glass;
    }
    let tex = m.texture("txDiffuse").map(|t| t.to_lowercase()).unwrap_or_default();
    if !cockpit && (sh.contains("damage_dirt") || h.paint.contains(&name)
        || (h.skin_textures.contains(&tex) && re(r"(paint|skin|body|chassis|livery|carpaint|coach)").is_match(&both))) {
        return Kind::Paint;
    }
    let em = m.prop("ksEmissive").map(|p| p.v3[0].max(p.v3[1]).max(p.v3[2])).unwrap_or(0.0);
    if cockpit && em > 0.05 {
        return Kind::Emissive;
    }
    Kind::Generic
}

// ----------------------------------------------------------- PBR values --

pub fn prop(m: &Material, n: &str) -> Option<f32> {
    m.prop(n).map(|p| p.value)
}

/// Perceptual roughness from a Blinn-Phong exponent and specular strength.
pub fn roughness(exp: f32, spec: f32) -> f32 {
    let n = exp.max(1.0);
    let alpha = (2.0 / (n + 2.0)).sqrt();
    let r = alpha.sqrt();
    let weak = (1.0 - (spec / 0.5).clamp(0.0, 1.0)) * 0.5;
    r + (1.0 - r) * weak
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn metalness(m: &Material) -> f32 {
    let f0 = prop(m, "fresnelC").unwrap_or(0.04);
    smooth(0.15, 0.5, f0).max(name_metal(m))
}

/// The metalness a material's name says (chrome 0.95, metal 0.6), else 0.
fn name_metal(m: &Material) -> f32 {
    let both = m.name.to_lowercase();
    if re(r"(chrome|cromo|polish|mirror)").is_match(&both) {
        0.95
    } else if re(r"(metal|alu|steel|iron|exhaust|titan)").is_match(&both) {
        0.6
    } else {
        0.0
    }
}

/// One texel of a reflective metal (`Tex::metal_bake`): AC1 reflects the
/// material's reflectance x maps blue there. Returns (metalness, roughness,
/// colour scale): metalness by `metalness`'s ramp on that texel's
/// reflectance (the material's: fresnelC, or what its name says, x blue);
/// roughness from the highlight (maps R scales the specular, G the exponent,
/// as `Role::Rough`) where it does not reflect, down to `cap` where it does;
/// AC1's dimming (`dim`) only where it is not metal. The Old Man's silencer
/// (blue about 0.55) is chrome, its side panels (0) dark: a name's metalness
/// scaled linearly by blue left the silencer half metal and satin.
#[allow(clippy::too_many_arguments)]
pub fn metal_texel(f0: f32, named: f32, exp: f32, spec: f32, dim: f32, cap: f32, r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let mt = smooth(0.15, 0.5, f0.max(named) * b);
    let hl = roughness((exp * g).max(1.0), spec * r).clamp(0.15, 0.85);
    (mt, hl + (hl.min(cap) - hl) * mt, dim + (1.0 - dim) * mt)
}

/// Whether AC1 lays the detail map under the diffuse: the multimap /
/// damage shaders do, unless the material switches it off (`useDetail` 0:
/// ks_toyota_ae86's rims carry a dark rim_detailmap.dds they never show).
pub fn uses_detail(m: &Material) -> bool {
    let sh = m.shader.to_lowercase();
    (sh.contains("multimap") || sh.contains("damage")) && prop(m, "useDetail").map(|v| v > 0.5).unwrap_or(true)
}

pub struct Pbr {
    pub rough: f32,
    pub metal: f32,
    pub tint: f32,
    /// AC1's dimming of the colour (`tint` before a reflective metal undid
    /// it): what a reflective metal's dull texels still get
    pub dim: f32,
}

pub fn pbr(m: &Material, kind: Kind) -> Pbr {
    let exp = prop(m, "ksSpecularEXP").unwrap_or(20.0);
    let spec = prop(m, "ksSpecular").unwrap_or(0.3);
    let lum = prop(m, "ksDiffuse").unwrap_or(0.4) + prop(m, "ksAmbient").unwrap_or(0.3);
    let mut tint = (lum / 0.6).clamp(0.15, 1.0);
    let (lo, hi) = match kind {
        Kind::Paint => (0.2, 0.55),
        Kind::Disc => (0.3, 0.7),
        _ => (0.15, 0.85),
    };
    let metal = metalness(m);
    let mut rough = roughness(exp, spec).clamp(lo, hi);
    let dim = tint;
    if let Some(cap) = reflective_metal(m, metal).filter(|_| shines(kind)) {
        rough = rough.min(cap);
        tint = 1.0;
    }
    Pbr { rough, metal, tint, dim }
}

/// The kinds `reflective_metal` applies to: general parts and rims (paint,
/// glass, lamps, discs and the rest keep their own rules).
pub fn shines(kind: Kind) -> bool {
    matches!(kind, Kind::Generic | Kind::Rim | Kind::RimBlur)
}

/// Stock chrome's roughness: EXT_MECH_CHROME over the stock cars, its paint
/// layer included (26 materials: p10 0.10, median 0.20, p90 0.25).
const CHROME_ROUGH: f32 = 0.20;
/// No stock metal part is rougher: EXT_MECH_EXHAUST (47: median 0.35) and
/// EXT_MECH_METAL (30: median 0.40) both reach 0.45 at p90.
const METAL_ROUGH_MAX: f32 = 0.45;

/// OURS: a metal AC1 shows by its reflection. AC1 keeps the sun highlight
/// (ksSpecular / ksSpecularEXP) and the environment reflection (fresnelC,
/// fresnelMaxLevel) apart, and a chrome part is often a weak, broad highlight
/// on a full reflection with little diffuse; EVO's one roughness drives both.
/// Read from the highlight alone, the La Shush Old Man's ext_chrome exhaust
/// (fresnelC 0.5, fresnelMaxLevel 1, ksSpecular 0.1 at 15, ksDiffuse 0.15)
/// came out at roughness 0.75 and a quarter of its colour: dull dark metal,
/// where AC1 shows it polished. A metal with a strong reflection takes stock
/// chrome's roughness (fresnelMaxLevel 0.8 and up) or at most stock metal's,
/// no highlight roughness map (stock metal parts carry none: 1 of 103) and its
/// colour undimmed (AC1's low diffuse is what makes it a mirror). With a maps
/// texture AC1 reflects only where its blue says, so that goes texel by texel
/// (`Tex::metal_bake`): the same ext_chrome is the Old Man's side panels too,
/// which a whole-material mirror turned to chrome. The roughness cap, or None
/// for anything else.
/// Rims too: the Old Man's five-spoke rims are the same ext_chrome, and as
/// Kind::Rim they skipped this and came out the dull dark metal described
/// above, where AC1 shows them chrome (`shines`).
pub fn reflective_metal(m: &Material, metal: f32) -> Option<f32> {
    if metal < 0.5 {
        return None;
    }
    let refl = prop(m, "fresnelMaxLevel").unwrap_or(0.0);
    if refl >= 0.8 {
        Some(CHROME_ROUGH)
    } else if refl >= 0.3 {
        Some(METAL_ROUGH_MAX)
    } else {
        None
    }
}

/// The strength of a lit screen (ours): stock ones give off 0.29 (int_lcd,
/// RX-7 FD) to 0.54 (X-Bow GT2) over their face.
pub const SCREEN_LIGHT: f32 = 0.5;

/// Linear brightness under which a lit picture gives off nothing, and over
/// which it gives off all of itself.
const GLOW_FLOOR: (f32, f32) = (0.008, 0.08);

/// What a lit part gives off, from its AC1 picture: black where the picture
/// is nearly black, and fading to black at the edge of a shape cut by alpha.
///
/// At night the game's exposure shows a light of strength 1 about 60 times
/// over white (La Shush Street, 30 Dec 2026: the "Vehicle" screen's 4, 6, 16
/// background came out bright blue, and BC1 noise of 2, 0, 2 round the RS
/// logo as purple blocks). Stock light maps are black where nothing is lit:
/// 0.4 % of their texels (median of 127, `examples/litlevel.rs`) lie between
/// black and 5 % grey, against 30..78 % of an AC1 picture's. The colour under
/// a transparent texel is anything (white and yellow blocks behind the
/// Street's dial numbers), so the cut edges glowed at full strength, as steps.
pub fn glow_image(img: &Image, cut: Option<f32>) -> Image {
    let step = |a: f32, b: f32, v: f32| { let t = ((v - a) / (b - a).max(1e-6)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) };
    let lut: Vec<f32> = (0..256).map(|i| srgb_lin(i as f32 / 255.0)).collect();
    let px = img.px.chunks_exact(4).flat_map(|c| {
        let v = [lut[c[0] as usize], lut[c[1] as usize], lut[c[2] as usize]];
        let mut f = step(GLOW_FLOOR.0, GLOW_FLOOR.1, v[0].max(v[1]).max(v[2]));
        if let Some(cut) = cut {
            f *= step(cut, 1.0, c[3] as f32 / 255.0).powi(2);
        }
        let o = v.map(|x| (lin_srgb(x * f) * 255.0 + 0.5) as u8);
        [o[0], o[1], o[2], 255]
    }).collect();
    Image { w: img.w, h: img.h, px }
}

// ------------------------------------------------------------ textures --

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Color,
    Normal,
    /// roughness baked from a multimap: exponent and specular x 1000
    Rough(u32, u32),
    Alpha,
    /// the diffuse alpha cut at a threshold (x 1000) into a hard 0 / 1 map:
    /// stock cut-out opacity maps are 0 / 1, and the game draws an opacity
    /// between as a screen-door dither (a window print over glass of alpha
    /// 0.3 came out stippled and grey)
    Cut(u32),
    /// a window print's colours, opaque (alpha 1): stock banner colour maps
    /// carry no alpha, and the cut-out shader reads the colour map's alpha
    /// (the window's glass coverage, 0.27 on the Momentum Ice) into its
    /// opacity, drawn as a screen-door dither. BC7 for the print's edges
    Print,
    /// what a lit part gives off (`glow_image`), with the alpha its shape is
    /// cut at x 1000 (0: not cut)
    Glow(u32),
    /// a brake disc's face as bare metal: `bare_metal` by this gain x 10
    Metal(u32),
    /// a grey mask: the brightest channel, scaled so the mask peaks at 1
    /// (AC1's coloured brake-glow map -> the stock white glow mask)
    Mask,
    /// an AC1 tiled detail map as a layer colour map (true: on paint; kept
    /// apart in the cache, the map itself is the same)
    Detail(bool),
    /// the detail layer's splat weight from the diffuse alpha (1 - a)
    Splat,
}

/// An AC1 tiled detail map laid as the EVO Green layer (ours; see
/// `Tex::detail_layer`).
pub struct DetailLayer {
    /// the detail as a colour map (textured details) ...
    pub map: Option<String>,
    /// ... else its flat colour (linear); [1; 3] with a map
    pub colour: [f32; 3],
    /// detail normal map and its strength (AC1 detailNormalBlend)
    pub normal: Option<(String, f32)>,
    /// the AC1 detailUVMultiplier: the layer's UV scale
    pub mult: f32,
    /// splat map (B = 1 - diffuse alpha); None: the whole surface (constant)
    pub splat: Option<String>,
}

/// A detail tiled this many times or more is laid as a flat layer of its
/// mean colour (no map, no detail normal), on the one shared base map.
/// Below it a textured detail is the layer's own colour map at AC1's
/// tiling and every detail keeps its normal map (txNormalDetail), as AC1
/// draws them. 4000 is the most any stock layer tiles on the Green layer
/// this uses (EVO 0.9.1's car materials: Green_UVscale p50 40, p90 800,
/// p99 1200, max 4000; 1406 of 3522 at 100 or more). Until 21 Nov 2026 the
/// cut was 100, which flattened nearly every interior: rss_gtm_mercer_v8's
/// plastics, metals, belts and straps (SEAMLESS_PLASTIC, metal_detail_1,
/// Seamless_Strap and their normal maps at 127..1111) drew as smooth flat
/// colour over the shading-only INT_2 atlas, "blurry and flat" up close
/// (the user, 21 Nov). Its INT_Chrome at 222222 stays flat.
/// History: from 2 Nov it was baked into the base map instead, after the La
/// Shush Street's EXT_Plastic (white EXT_Skin9 under carbon_fiber2 at 400)
/// drew white - the Blue-layer bug fixed on 8 Nov (`apply_detail`: Blue
/// never multiplied). Baked, every such detail made its own copy of the
/// diffuse: rss_gtm_mercer_v8's 2022_Chassis_P livery is shared by 17
/// materials with 13 fine details (carbon, plastic, metals at 155..2222),
/// 14 copies per skin, which held its 8 skins to 1024. A flat diffuse
/// under its detail still takes the detail as its base map
/// (`flat_base_detail`).
pub const FINE_DETAIL: f32 = 4000.0;

/// The variance of an image's colour (sRGB 0..1), sampled.
pub fn colour_var(d: &Image) -> f32 {
    let mu = mean(d);
    let n = ((d.w * d.h) as usize / 4096).max(1);
    let mut s = 0f32;
    let mut c = 0f32;
    for p in d.px.chunks_exact(4).step_by(n) {
        s += (0..3).map(|k| (p[k] as f32 / 255.0 - mu[k]).powi(2)).sum::<f32>();
        c += 1.0;
    }
    s / c.max(1.0)
}

/// kn5 / skin texture -> encoded EVO texture, once per source and role.
pub struct Tex<'a> {
    k: &'a Kn5<'a>,
    by_name: HashMap<String, usize>,
    /// content\cars\<id>
    pub base: String,
    done: HashMap<(u64, Role), Option<String>>,
    /// reflective metals' (colour, metalness, roughness) bakes
    metal_done: HashMap<u64, Option<(String, String, String)>>,
    used_names: HashSet<String>,
    /// mean linear colour of baked albedo textures, by path
    means: HashMap<String, [f32; 3]>,
    /// the same over (1 - diffuse alpha): the share a detail layer scales
    means_under: HashMap<String, [f32; 3]>,
    /// longest side for colour maps / everything else (ours: stock cars top
    /// out at 4096; ACECONV_TEXMAX lowers both)
    pub max_color: u32,
    pub max_other: u32,
    /// longest side the size plan (`plan_caps`) allows the car's shared
    /// textures / a skin's own ones; u32::MAX = not planned
    pub shared_cap: u32,
    pub skin_cap: u32,
    /// measuring pass: nothing is encoded, `put` records what it would write
    pub measure: bool,
    measured: Vec<Planned>,
    /// encoded textures by pixel identity: identical output is written once
    by_pixels: HashMap<u64, String>,
    pub count: usize,
    pub bytes: usize,
    pub notes: Vec<String>,
    decodes: std::cell::Cell<usize>,
    decode_secs: std::cell::Cell<f64>,
    hits: std::cell::Cell<usize>,
}

/// One texture the measuring pass saw (unique pixels), at the size it had
/// with no plan.
struct Planned {
    w: u32,
    h: u32,
    fmt: Fmt,
    /// sized by the colour cap (`max_color`) rather than `max_other`
    colour: bool,
    /// the skin folder it is in (one livery's own), None: the car's shared
    skin: Option<String>,
}

/// What one livery of a converted car may take - the shared textures plus
/// that skin's own: the largest stock car carries 553 MB of mips (stock:
/// 132..553, p90 369). Per livery, not per package: EVO streams texture
/// pages on demand (64 KiB tiles into its tile pool), so only the livery
/// on screen is in video memory, and counting every skin as if all were
/// made a car with more skins look worse (rss_gtm_mercer_v8: 8 skins held
/// to 2048 where one gets 4096).
pub const TEXTURE_PLAN_BYTES: usize = 550 << 20;
/// What a whole package's textures may take (every skin): a ceiling for
/// download and disk, so a car with dozens of skins stays shareable.
pub const TEXTURE_PACKAGE_BYTES: usize = 2048 << 20;

pub fn h64(b: &[u8]) -> u64 {
    // every byte, 8 at a time. A sample (every 16th byte of a 16 MB file)
    // read only byte 0 of each DXT5 block, the alpha endpoint: nforce_e30's
    // RedBull and OnlyFans body.dds (4096 DXT5, alpha 0 throughout) hashed
    // the same, and RedBull drew OnlyFans' livery. This is the texture and
    // skin de-dupe key, so it must see the whole file.
    let mut h: u64 = 0xcbf29ce484222325 ^ (b.len() as u64).wrapping_mul(0x9e3779b97f4a7c15);
    let mut it = b.chunks_exact(8);
    for c in &mut it {
        let w = u64::from_le_bytes(c.try_into().unwrap());
        h = (h ^ w).wrapping_mul(0x9e3779b97f4a7c15).rotate_left(29);
    }
    for &c in it.remainder() {
        h = (h ^ c as u64).wrapping_mul(0x100000001b3);
    }
    h ^ (h >> 31)
}

pub fn slug(s: &str) -> String {
    let stem = s.rsplit_once('.').map(|(a, _)| a).unwrap_or(s);
    let mut o = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            o.push(c.to_ascii_lowercase());
        } else if !o.ends_with('_') {
            o.push('_');
        }
    }
    let o = o.trim_matches('_').to_string();
    if o.is_empty() { "tex".into() } else { o.chars().take(48).collect() }
}

/// The mean of an image (linear 0..1 per channel, alpha last).
pub fn mean(img: &Image) -> [f32; 4] {
    let mut s = [0f64; 4];
    let n = (img.w * img.h).max(1) as f64;
    let step = ((img.w * img.h) as usize / 65536).max(1);
    let mut cnt = 0f64;
    for p in img.px.chunks_exact(4).step_by(step) {
        for k in 0..4 {
            s[k] += p[k] as f64 / 255.0;
        }
        cnt += 1.0;
    }
    let _ = n;
    [(s[0] / cnt) as f32, (s[1] / cnt) as f32, (s[2] / cnt) as f32, (s[3] / cnt) as f32]
}

/// Colour maps as stock cars store them: BC1 sRGB (`_d` maps) when the
/// image is opaque, BC7 sRGB when it has alpha or is a paint livery
/// (measured: stock cars hold 2..35 BC1 sRGB and 10..48 BC7 sRGB textures).
pub fn colour_format(img: &Image, paint: bool) -> Fmt {
    let opaque = img.px.chunks_exact(4).step_by(7).all(|c| c[3] == 255);
    if opaque && !paint { Fmt::Bc1D } else { Fmt::Bc7 }
}

pub fn srgb_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn lin_srgb(l: f32) -> f32 {
    let l = l.max(0.0);
    if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

// OURS: paint keeps AC1's albedo. A tone curve (0.85 x v^0.75, fitted on the
// ks_mazda_miata / ks_mazda_mx5_na colours, where Kunos lifted black 0.002 ->
// 0.013) lifted every dark colour while bright ones stayed: the La Shush Old
// Man's black side panels baked 3x brighter (sRGB 8 -> 25) and converted cars
// read greyer than in AC1. Drive-tested against AC1's own colours on 7 Nov
// 2026: AC1's colours matched AC1. A full clear coat (1.0, the stock-livery
// median) was tried on top and read as chrome on the black side panels; the
// stock solid finish below stays.

fn is_flat_normal(img: &Image) -> bool {
    let step = ((img.w * img.h) as usize / 65536).max(1);
    let mut dev = 0f64;
    let mut n = 0f64;
    for p in img.px.chunks_exact(4).step_by(step) {
        dev += ((p[0] as f64 - 128.0).abs() + (p[1] as f64 - 128.0).abs()) / 255.0;
        n += 1.0;
    }
    dev / n.max(1.0) < 0.01
}

impl<'a> Tex<'a> {
    pub fn new(k: &'a Kn5<'a>, id: &str) -> Tex<'a> {
        let by_name = k.textures.iter().enumerate().filter(|(_, t)| t.active).map(|(i, t)| (t.name.to_lowercase(), i)).collect();
        let lim = std::env::var("ACECONV_TEXMAX").ok().and_then(|v| v.parse().ok()).unwrap_or(4096u32);
        Tex {
            k, by_name, base: format!("content\\cars\\{id}"), done: HashMap::new(), metal_done: HashMap::new(), used_names: HashSet::new(), means: HashMap::new(),
            means_under: HashMap::new(),
            max_color: lim.min(4096), max_other: lim.min(2048), shared_cap: u32::MAX, skin_cap: u32::MAX,
            measure: false, measured: Vec::new(), by_pixels: HashMap::new(), count: 0, bytes: 0, notes: Vec::new(), decodes: Default::default(), decode_secs: Default::default(), hits: Default::default(),
        }
    }

    /// The source bytes of a texture: the skin's own file when the skin
    /// replaces it, else the kn5's embedded one.
    pub fn source(&self, name: &str, skin: Option<&Path>) -> Option<(Vec<u8>, bool)> {
        if name.is_empty() || name.eq_ignore_ascii_case("null.dds") {
            return None;
        }
        if let Some(dir) = skin {
            if let Some(p) = crate::ac1::car::find_ci(dir, name) {
                if let Ok(b) = std::fs::read(&p) {
                    return Some((b, true));
                }
            }
        }
        let i = *self.by_name.get(&name.to_lowercase())?;
        Some((self.k.textures[i].data.to_vec(), false))
    }

    pub fn image(&self, name: &str, skin: Option<&Path>) -> Option<(Image, bool, u64)> {
        let (b, from_skin) = self.source(name, skin)?;
        let h = h64(&b);
        self.decode(h, &b).map(|img| (img, from_skin, h))
    }

    /// The picture whose alpha is how much of the material shows, where the
    /// material has one and it is there: its name and it.
    pub fn opacity<'m>(&self, m: &'m Material, skin: Option<&Path>) -> Option<(&'m str, Image)> {
        let of = |slot| m.texture(slot).filter(|t| !t.is_empty()).and_then(|t| Some((t, self.image(t, skin)?.0)));
        of(opacity_slot(m)).or_else(|| of("txDiffuse"))
    }

    /// The colour picture as AC1 shows it: with the alpha of `opacity`.
    pub fn shown(&self, m: &Material, skin: Option<&Path>) -> Option<Image> {
        let img = self.image(m.texture("txDiffuse")?, skin)?.0;
        if opacity_slot(m) == "txDiffuse" {
            return Some(img);
        }
        Some(match self.opacity(m, skin) {
            Some((_, a)) => with_alpha(&img, &a),
            None => img,
        })
    }

    /// Decode a source image whose bytes hash to `h`, through the decode
    /// cache (counted for the timing note).
    fn decode(&self, h: u64, b: &[u8]) -> Option<Image> {
        if let Some(img) = decode_cache_get(h) {
            self.hits.set(self.hits.get() + 1);
            return Some(img);
        }
        let t = std::time::Instant::now();
        let r = match texture::decode_any(b) {
            Ok(img) if img.w > 0 && img.h > 0 => Some(img),
            _ => None,
        };
        self.decodes.set(self.decodes.get() + 1);
        self.decode_secs.set(self.decode_secs.get() + t.elapsed().as_secs_f64());
        if let Some(img) = &r {
            decode_cache_put(h, img);
        }
        r
    }

    /// (source images decoded, seconds spent decoding, decodes the cache saved)
    pub fn decode_stats(&self) -> (usize, f64, usize) {
        (self.decodes.get(), self.decode_secs.get(), self.hits.get())
    }

    /// The longest side for a new texture (ours): the caps above, then the
    /// size plan (`plan_caps`: one size for every skin's own textures, one
    /// for the shared ones). `own`: the texture goes to a skin's folder.
    /// Backstop: unplanned, past 560 MB of mips at most 1024, past 700 MB at
    /// most 512 (at 200 / 320 MB it cut the Pagani's 2048 skins to 1024 /
    /// 512); planned, at most 512 past a quarter over the package ceiling
    /// (the plan is exact: it only catches a stage the measuring pass
    /// missed).
    ///
    /// RULE: every skin gets the same size, decided before anything is
    /// encoded. Example: rss_gtm_mercer_v8 (8 skins of 4096 liveries, ~20
    /// textures per skin made from each) - capped as it went, the first
    /// skins took the budget at 4096 and the last three (the "2026 ..."
    /// skins, last by name) came out at 512, blurred; and a non-default skin
    /// was always held to 2048 even when the car had room for its 4096.
    fn cap(&self, colour: bool, own: bool) -> u32 {
        let mut c = if colour { self.max_color } else { self.max_other };
        if self.measure {
            return c;
        }
        c = c.min(if own { self.skin_cap } else { self.shared_cap });
        if self.skin_cap != u32::MAX {
            if self.bytes > TEXTURE_PACKAGE_BYTES / 4 * 5 {
                c = c.min(512);
            }
        } else if self.bytes > 700 << 20 {
            c = c.min(512);
        } else if self.bytes > 560 << 20 {
            c = c.min(1024);
        }
        c
    }

    /// The size plan from a measuring pass (`measure`): the largest skin
    /// cap, then the largest shared cap (never below the skins'), with
    /// which the shared textures plus the largest livery fit `livery` and
    /// the whole package fits `package`. Skins come first: a livery is what
    /// a car is looked at for. Returns (shared, skin, bytes of the largest
    /// livery, bytes of the package).
    pub fn plan_caps(&self, livery: usize, package: usize) -> (u32, u32, usize, usize) {
        let sizes = [4096u32, 2048, 1024, 512];
        let totals = |shared: u32, skin: u32| -> (usize, usize) {
            let mut shared_b = 0usize;
            let mut per: HashMap<&str, usize> = HashMap::new();
            for p in &self.measured {
                let lim = if p.skin.is_some() { skin } else { shared };
                let c = if p.colour { self.max_color.min(lim) } else { self.max_other.min(lim) };
                let (w, h) = texture::resized_dims(p.w, p.h, c);
                let b = texture::paged_bytes(w, h, p.fmt);
                match &p.skin {
                    Some(s) => *per.entry(s.as_str()).or_default() += b,
                    None => shared_b += b,
                }
            }
            (shared_b + per.values().copied().max().unwrap_or(0), shared_b + per.values().sum::<usize>())
        };
        for &skin in &sizes {
            for &shared in sizes.iter().filter(|&&s| s >= skin) {
                let (l, p) = totals(shared, skin);
                if l <= livery && p <= package {
                    return (shared, skin, l, p);
                }
            }
        }
        let (l, p) = totals(512, 512);
        (512, 512, l, p)
    }

    /// The measuring pass's textures (unique pixels) and their bytes with no
    /// plan.
    pub fn measured(&self) -> (usize, usize) {
        let b = self.measured.iter().map(|p| texture::paged_bytes(p.w, p.h, p.fmt)).sum();
        (self.measured.len(), b)
    }

    fn unique_path(&mut self, dir: &str, stem: &str) -> String {
        let mut p = format!("{dir}\\{stem}.texture");
        let mut n = 2;
        while self.used_names.contains(&p.to_lowercase()) {
            p = format!("{dir}\\{stem}_{n}.texture");
            n += 1;
        }
        self.used_names.insert(p.to_lowercase());
        p
    }

    /// A texture made by the converter (not one AC1 map) under
    /// `<car>\<dir>\<stem>.texture`, counted in the car's budget; its path.
    pub fn put_own(&mut self, files: &mut Files, dir: &str, stem: &str, img: &Image, fmt: Fmt, srgb: bool, src: &str) -> String {
        let d = format!("{}\\{dir}", self.base);
        let p = self.unique_path(&d, stem);
        // colour maps are the sRGB ones (the size plan sizes them as colour)
        self.put(files, &p, img, fmt, srgb, src, srgb);
        p
    }

    /// `src`: the AC1 texture's relative name (the header's source path).
    /// `colour`: sized by the colour cap. Returns the texture's path: an
    /// earlier one with the same pixels when there is one (RULE: identical
    /// textures are written once - rss_gtm_mercer_v8's first skin made 22
    /// textures from its livery, 15 different).
    fn put(&mut self, files: &mut Files, path: &str, img: &Image, fmt: Fmt, srgb: bool, src: &str, colour: bool) -> String {
        let key = texture::pixel_key(img, fmt, srgb);
        if let Some(p) = self.by_pixels.get(&key) {
            return p.clone();
        }
        self.by_pixels.insert(key, path.to_string());
        if self.measure {
            let lp = path.to_lowercase();
            let skin = lp.split_once("\\skins\\").map(|(_, r)| r.split('\\').next().unwrap_or("").to_string());
            self.measured.push(Planned { w: img.w, h: img.h, fmt, colour, skin });
            files.put(path, Vec::new());
            files.put(&format!("{path}mips"), Vec::new());
            return path.to_string();
        }
        let e = texture::encode(img, fmt, srgb, src);
        self.count += 1;
        self.bytes += e.mips.len();
        files.put(path, e.header);
        files.put(&format!("{path}mips"), e.mips);
        path.to_string()
    }

    /// Write a grey mask the converter made.
    pub fn made(&mut self, files: &mut Files, stem: &str, img: &Image) -> String {
        let p = self.unique_path(&format!("{}\\texture", self.base), stem);
        self.put(files, &p, img, Fmt::Bc4, false, &format!("{stem}.png"), false)
    }

    /// The material's AC1 detail map when it goes to a layer
    /// (`detail_layer`) instead of the base map: a multimap detail with
    /// detailUVMultiplier >= 1. Baked, a tiled detail's texels are averaged
    /// away (multipliers of 50..400 put hundreds of tiles across one base
    /// texel: carbon weave, leather grain, alcantara turn flat), and every
    /// detail variant of one diffuse duplicates the whole base map (the
    /// Pagani: six 2048 copies of EXT_Skin per skin, which then hit the
    /// texture budget and came out at 1024 / 512). A multiplier under 1
    /// (0 = one constant texel) stays baked, and so does a flat detail on
    /// paint. A layer takes it only below `FINE_DETAIL`. Returns (image,
    /// hash, multiplier, textured: colour variance > 0.0002; else a flat
    /// colour).
    pub fn tiled_detail(&self, m: &Material, skin: Option<&Path>, paint: bool) -> Option<(Image, u64, f32, bool)> {
        let name = m.texture("txDetail").filter(|_| uses_detail(m))?;
        let mult = prop(m, "detailUVMultiplier").unwrap_or(1.0).abs();
        if mult < 1.0 {
            return None;
        }
        let (d, _, h) = self.image(name, skin)?;
        let textured = colour_var(&d) > 0.0002;
        // a flat detail on paint is the livery colour (Kunos street cars):
        // it stays in the base map, where no paint channel can touch it
        if paint && !textured {
            return None;
        }
        Some((d, h, mult, textured))
    }

    /// RULE: a skin's own CSP config (`<skin>\ext_config.ini`) that swaps a
    /// paint material to `stPerPixelMultiMap_specular` and gives it a
    /// one-colour `txSpecular` file paints that colour where the diffuse's
    /// alpha leaves the surface to the detail. Example: rss_gtm_mercer_v8's
    /// "2026 ... Verstappen #3" skins - 2022_Chassis_P is black with alpha 0
    /// over the body, the skin's chassis_paints_1 detail is a flat grey, and
    /// the blue (0, 111, 223) the author's preview shows is only in
    /// 2022_Chassis_P_spec.dds, fed to EXT_Paint by that replacement. Read
    /// without it, the body came out black. The colour tints the detail
    /// (colour x detail, linear, as AC1's detail multiplies): measured on
    /// the author's AC1 render (preview.jpg; the white number board at its
    /// texture's level, so the lighting reads 1:1), the paint shows at 0.3
    /// of the file's blue after the shading the red livery gets - the
    /// skin's grey detail is 0.21 linear. Laid as the file's colour alone,
    /// the body drew a light sky blue where AC1 shows steel blue. Only a
    /// flat (one-colour) file counts: what CSP does with a patterned one is
    /// not known here.
    /// Returns (file hash, colour sRGB 0..1).
    pub fn skin_csp_paint(&self, m: &Material, skin: &Path) -> Option<(u64, [f32; 3])> {
        let p = crate::ac1::car::find_ci(skin, "ext_config.ini")?;
        let secs = crate::car::fx::parse_csp(&String::from_utf8_lossy(&std::fs::read(p).ok()?));
        for s in secs.iter().filter(|s| s.name.to_lowercase().starts_with("shader_replacement")) {
            let ours = s.get("MATERIALS").is_some_and(|v| crate::car::fx::name_list(v).iter().any(|n| n.eq_ignore_ascii_case(&m.name)));
            if !ours || !s.get("SHADER").is_some_and(|v| v.trim().eq_ignore_ascii_case("stPerPixelMultiMap_specular")) {
                continue;
            }
            // RESOURCE_n = txSpecular, RESOURCE_FILE_n = <file>
            for (k, v) in &s.keys {
                let Some(n) = k.to_uppercase().strip_prefix("RESOURCE_").map(str::to_string) else { continue };
                if n.starts_with("FILE") || !v.trim().eq_ignore_ascii_case("txSpecular") {
                    continue;
                }
                let file = s.get(&format!("RESOURCE_FILE_{n}"))?.trim().to_string();
                let (img, from_skin, h) = self.image(&file, Some(skin))?;
                if !from_skin || colour_var(&img) > 0.0002 {
                    return None;
                }
                let mu = mean(&img);
                return Some((h, [mu[0], mu[1], mu[2]]));
            }
        }
        None
    }

    /// The base colour of a material as AC1 shows it: the diffuse map times
    /// the detail map where the diffuse alpha is 0 (AC1 multimap rule:
    /// colour = diffuse x lerp(detail, 1, diffuse alpha); Kunos street cars
    /// keep their paint colour in the detail map: ks_mazda_miata's Skin_00 is
    /// a light grey with alpha 0 and each skin's metal_detail.dds is the
    /// colour). A detail that goes to a layer (`tiled_detail`) is left out
    /// of the map. Returns (path, mean linear colour as shown, layer
    /// included).
    pub fn albedo(&mut self, files: &mut Files, m: &Material, skin: Option<(&str, &Path)>, paint: bool) -> Option<(String, [f32; 3])> {
        let dname = m.texture("txDiffuse").unwrap_or("").to_string();
        let (img, from_skin, h) = self.image(&dname, skin.map(|s| s.1))?;
        let detail_name = m.texture("txDetail").filter(|_| uses_detail(m)).unwrap_or("").to_string();
        let layered = self.tiled_detail(m, skin.map(|s| s.1), paint).map(|d| if d.2 >= FINE_DETAIL { (d.0, d.1, d.2, false) } else { d });
        let det = self.image(&detail_name, skin.map(|s| s.1));
        let mult = prop(m, "detailUVMultiplier").unwrap_or(1.0).abs().max(0.01);
        let dh = det.as_ref().map(|d| d.2).unwrap_or(0);
        // a skin's own CSP paint colour (`skin_csp_paint`) takes the area
        // the diffuse alpha leaves open, in place of the detail
        let csp = if paint { skin.and_then(|(_, sp)| self.skin_csp_paint(m, sp)) } else { None };
        let layered = if csp.is_some() { None } else { layered };
        // a layered detail is not in the base map: one base per diffuse
        let key = if let Some((ch, _)) = csp {
            (h ^ ch.rotate_left(29) ^ 0xc5b0_9a17 ^ (paint as u64) << 63, Role::Color)
        } else if layered.is_some() {
            (h ^ 0x5eed_1a7e ^ (paint as u64) << 63, Role::Color)
        } else {
            (h ^ dh.rotate_left(17) ^ (paint as u64) << 63 ^ (mult.to_bits() as u64) << 7, Role::Color)
        };
        let lut: Vec<f32> = (0..256).map(|i| srgb_lin(i as f32 / 255.0)).collect();
        // the layer's mean (linear): only for the mean colour
        let layer_mean = layered.as_ref().map(|(d, _, _, _)| {
            let mu = mean(d);
            [srgb_lin(mu[0]), srgb_lin(mu[1]), srgb_lin(mu[2])]
        });
        // shown mean = mean(v a) + layer mean x mean(v (1 - a))
        let shown = |s: &Self, p: &str| -> [f32; 3] {
            let all = s.means.get(p).copied().unwrap_or([0.5; 3]);
            match (&layer_mean, s.means_under.get(p)) {
                (Some(lm), Some(u)) => [all[0] - u[0] + lm[0] * u[0], all[1] - u[1] + lm[1] * u[1], all[2] - u[2] + lm[2] * u[2]],
                _ => all,
            }
        };
        if let Some(Some(p)) = self.done.get(&key) {
            let p = p.clone();
            let c = shown(self, &p);
            return Some((p, c));
        }
        let dir = match (from_skin, skin) {
            (true, Some((sname, _))) => format!("{}\\skins\\{}", self.base, slug(sname)),
            // the skin's CSP colour makes it skin-specific
            (false, Some((sname, _))) if csp.is_some() => format!("{}\\skins\\{}", self.base, slug(sname)),
            _ => match skin {
                // a detail map from the skin also makes this skin-specific
                Some((sname, sp)) if layered.is_none() && crate::ac1::car::find_ci(sp, &detail_name).is_some() => format!("{}\\skins\\{}", self.base, slug(sname)),
                _ => format!("{}\\texture", self.base),
            },
        };
        let own = dir.contains("\\skins\\");
        let img = texture::resize_to(&img, self.cap(true, own), true);
        // the detail's mean colour (linear): the CSP colour tints it
        let det_lin = det.as_ref().map(|d| {
            let mu = mean(&d.0);
            [srgb_lin(mu[0]), srgb_lin(mu[1]), srgb_lin(mu[2])]
        }).unwrap_or([1.0; 3]);
        let det_img = if layered.is_some() || csp.is_some() { None } else { det.map(|d| d.0) };
        let (dmean, tiled) = match (&det_img, csp) {
            (_, Some((_, c))) => ([srgb_lin(c[0]) * det_lin[0], srgb_lin(c[1]) * det_lin[1], srgb_lin(c[2]) * det_lin[2]], false),
            (Some(d), None) => {
                let mu = mean(d);
                ([srgb_lin(mu[0]), srgb_lin(mu[1]), srgb_lin(mu[2])], colour_var(d) > 0.002 && mult <= 16.0)
            }
            (None, None) => ([1.0; 3], false),
        };
        let has_detail = det_img.is_some() || layered.is_some() || csp.is_some();
        let replace = csp.is_some();
        let dmean = if layered.is_some() { [1.0; 3] } else { dmean };
        let (w, hh) = (img.w, img.h);
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut sum = [0f64; 3];
        let mut under = [0f64; 3];
        for y in 0..hh {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let c = &img.px[i..i + 4];
                let a = if has_detail { c[3] as f32 / 255.0 } else { 1.0 };
                let d = if tiled {
                    let dd = det_img.as_ref().unwrap();
                    let dx = ((x as f32 / w as f32 * mult * dd.w as f32) as u32) % dd.w;
                    let dy = ((y as f32 / hh as f32 * mult * dd.h as f32) as u32) % dd.h;
                    let j = ((dy * dd.w + dx) * 4) as usize;
                    [lut[dd.px[j] as usize], lut[dd.px[j + 1] as usize], lut[dd.px[j + 2] as usize]]
                } else {
                    dmean
                };
                for k in 0..3 {
                    let v = if replace { lut[c[k] as usize] * a + d[k] * (1.0 - a) } else { lut[c[k] as usize] * (d[k] + (1.0 - d[k]) * a) };
                    sum[k] += v as f64;
                    under[k] += (v * (1.0 - a)) as f64;
                    px[i + k] = (lin_srgb(v) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
                px[i + 3] = if has_detail { 255 } else { c[3] };
            }
        }
        let n = (w * hh).max(1) as f64;
        let mean_lin = [(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32];
        let out = Image { w, h: hh, px };
        let p = self.unique_path(&dir, &slug(&dname));
        let fmt = colour_format(&out, paint);
        let src = ac1_name(&dname, from_skin, skin.map(|s| s.0));
        let p = self.put(files, &p, &out, fmt, true, &src, true);
        self.done.insert(key, Some(p.clone()));
        self.means.insert(p.clone(), mean_lin);
        self.means_under.insert(p.clone(), [(under[0] / n) as f32, (under[1] / n) as f32, (under[2] / n) as f32]);
        let c = shown(self, &p);
        Some((p, c))
    }

    /// The EVO path of texture `name` in `role` (None: missing, flat or black
    /// where that means "no map"). `skin`: the skin folder that may replace it.
    pub fn get(&mut self, files: &mut Files, name: &str, role: Role, skin: Option<(&str, &Path)>) -> Option<String> {
        // the same source in the same role is done once: look it up by the
        // source bytes before decoding them (a 4096 skin decoded again for
        // every livery and section that names it)
        let (b, from_skin) = self.source(name, skin.map(|s| s.1))?;
        let h = h64(&b);
        let key = (h, role);
        if let Some(p) = self.done.get(&key) {
            return p.clone();
        }
        let img = self.decode(h, &b)?;
        drop(b);
        let dir = match (from_skin, skin) {
            (true, Some((sname, _))) => format!("{}\\skins\\{}", self.base, slug(sname)),
            _ => format!("{}\\texture", self.base),
        };
        let own = dir.contains("\\skins\\");
        let stem = slug(name);
        let src = ac1_name(name, from_skin, skin.map(|s| s.0));
        let out = match role {
            Role::Color => {
                let img = texture::resize_to(&img, self.cap(true, own), true);
                let p = self.unique_path(&dir, &stem);
                let fmt = colour_format(&img, false);
                Some(self.put(files, &p, &img, fmt, true, &src, true))
            }
            Role::Print => {
                let img = texture::resize_to(&img, self.cap(true, own), true);
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_print"));
                Some(self.put(files, &p, &a, Fmt::Bc7, true, &src, true))
            }
            Role::Metal(gain) => {
                let img = texture::resize_to(&img, self.cap(true, own), true);
                let lut: Vec<u8> = (0..256).map(|v| (lin_srgb(bare_metal(srgb_lin(v as f32 / 255.0), gain as f32 / 10.0)) * 255.0).round() as u8).collect();
                let px = img.px.chunks_exact(4).flat_map(|c| [lut[c[0] as usize], lut[c[1] as usize], lut[c[2] as usize], 255]).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_metal"));
                let fmt = colour_format(&a, false);
                Some(self.put(files, &p, &a, fmt, true, &src, true))
            }
            Role::Glow(cut) => {
                let img = texture::resize_to(&img, self.cap(true, own), true);
                let a = glow_image(&img, (cut > 0).then_some(cut as f32 / 1000.0));
                let p = self.unique_path(&dir, &format!("{stem}_glow"));
                Some(self.put(files, &p, &a, Fmt::Bc7, true, &src, true))
            }
            Role::Normal => {
                if is_flat_normal(&img) {
                    None
                } else {
                    let img = texture::resize_to(&img, self.cap(false, own), false);
                    let p = self.unique_path(&dir, &format!("{stem}_nm"));
                    Some(self.put(files, &p, &img, Fmt::Bc6h, false, &src, false))
                }
            }
            Role::Alpha => {
                let img = texture::resize_to(&img, self.cap(false, own), false);
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| [c[3], c[3], c[3], 255]).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_at"));
                Some(self.put(files, &p, &a, Fmt::Bc4, false, &src, false))
            }
            Role::Cut(t) => {
                let img = texture::resize_to(&img, self.cap(false, own), false);
                let cut = (t as f32 / 1000.0 * 255.0).round() as u8;
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| { let v = if c[3] >= cut { 255 } else { 0 }; [v, v, v, 255] }).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_cut"));
                Some(self.put(files, &p, &a, Fmt::Bc4, false, &src, false))
            }
            Role::Mask => {
                let img = texture::resize_to(&img, self.cap(false, own), false);
                let peak = img.px.chunks_exact(4).map(|c| c[0].max(c[1]).max(c[2])).max().unwrap_or(0).max(1) as f32;
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| {
                    let v = (c[0].max(c[1]).max(c[2]) as f32 * 255.0 / peak).round().min(255.0) as u8;
                    [v, v, v, 255]
                }).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_mask"));
                Some(self.put(files, &p, &a, Fmt::Bc4, false, &src, false))
            }
            Role::Detail(_) => {
                // the AC1 detail colours as they multiply the base
                let img = texture::resize_to(&img, self.cap(true, own), true);
                let px = img.px.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
                let img = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_detail"));
                Some(self.put(files, &p, &img, Fmt::Bc1D, true, &src, true))
            }
            Role::Splat => {
                // where the detail shows (1 - diffuse alpha), linear, in every
                // channel: the detail layer reads its own, the template's
                // other layers are off
                let img = texture::resize_to(&img, self.cap(false, own), false);
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| [255 - c[3], 255 - c[3], 255 - c[3], 255]).collect();
                let a = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_splat"));
                Some(self.put(files, &p, &a, Fmt::Bc1, false, &src, false))
            }
            Role::Rough(e, s) => {
                let (exp, spec) = (e as f32 / 1000.0, s as f32 / 1000.0);
                let img = texture::resize_to(&img, self.cap(false, own), false);
                // R = specular mask, G = glossiness (exponent multiplier)
                let px: Vec<u8> = img.px.chunks_exact(4).flat_map(|c| {
                    let r = roughness((exp * (c[1] as f32 / 255.0)).max(1.0), spec * (c[0] as f32 / 255.0));
                    let v = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
                    [v, v, v, 255]
                }).collect();
                let rimg = Image { w: img.w, h: img.h, px };
                let p = self.unique_path(&dir, &format!("{stem}_r"));
                Some(self.put(files, &p, &rimg, Fmt::Bc4, false, &src, false))
            }
        };
        self.done.insert(key, out.clone());
        out
    }
}

impl<'a> Tex<'a> {
    /// A reflective metal (`reflective_metal`) whose maps texture says where
    /// it reflects, texel by texel (`metal_texel`): the colour (AC1's dimming
    /// only off the metal), a metalness map and a roughness map, on the
    /// diffuse's texels (the maps sampled at the same UV). None without both
    /// textures. Returns (colour, metalness, roughness) paths.
    pub fn metal_bake(&mut self, files: &mut Files, m: &Material, skin: Option<(&str, &Path)>, dim: f32, cap: f32) -> Option<(String, String, String)> {
        let dname = m.texture("txDiffuse")?.to_string();
        let mname = m.texture("txMaps")?.to_string();
        let (dimg, d_skin, hd) = self.image(&dname, skin.map(|s| s.1))?;
        let (mimg, m_skin, hm) = self.image(&mname, skin.map(|s| s.1))?;
        let f0 = prop(m, "fresnelC").unwrap_or(0.04);
        let named = name_metal(m);
        let exp = prop(m, "ksSpecularEXP").unwrap_or(20.0);
        let spec = prop(m, "ksSpecular").unwrap_or(0.3);
        let mut key = hd ^ hm.rotate_left(23);
        for (k, v) in [f0, named, exp, spec, dim, cap].into_iter().enumerate() {
            key ^= (v.to_bits() as u64).rotate_left(7 + 9 * k as u32);
        }
        if let Some(v) = self.metal_done.get(&key) {
            return v.clone();
        }
        let own = (d_skin || m_skin) && skin.is_some();
        let img = texture::resize_to(&dimg, self.cap(true, own), true);
        let (w, h) = (img.w, img.h);
        let lut: Vec<f32> = (0..256).map(|i| srgb_lin(i as f32 / 255.0)).collect();
        let n = (w * h * 4) as usize;
        let (mut col, mut met, mut rou) = (vec![0u8; n], vec![0u8; n], vec![0u8; n]);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let mx = (x as u64 * mimg.w as u64 / w as u64) as u32;
                let my = (y as u64 * mimg.h as u64 / h as u64) as u32;
                let j = ((my * mimg.w + mx) * 4) as usize;
                let c = |k: usize| mimg.px[j + k] as f32 / 255.0;
                let (mt, r, t) = metal_texel(f0, named, exp, spec, dim, cap, c(0), c(1), c(2));
                for k in 0..3 {
                    col[i + k] = (lin_srgb(lut[img.px[i + k] as usize] * t) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
                col[i + 3] = img.px[i + 3];
                let mv = (mt.clamp(0.0, 1.0) * 255.0).round() as u8;
                let rv = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
                met[i..i + 4].copy_from_slice(&[mv, mv, mv, 255]);
                rou[i..i + 4].copy_from_slice(&[rv, rv, rv, 255]);
            }
        }
        let dir = if d_skin || m_skin {
            match skin {
                Some((sname, _)) => format!("{}\\skins\\{}", self.base, slug(sname)),
                None => format!("{}\\texture", self.base),
            }
        } else {
            format!("{}\\texture", self.base)
        };
        let (dstem, mstem) = (slug(&dname), slug(&mname));
        let col = Image { w, h, px: col };
        let cp = self.unique_path(&dir, &format!("{dstem}_metalc"));
        let fmt = colour_format(&col, false);
        let cp = self.put(files, &cp, &col, fmt, true, &ac1_name(&dname, d_skin, skin.map(|s| s.0)), true);
        let mp = self.unique_path(&dir, &format!("{mstem}_metal"));
        let mp = self.put(files, &mp, &Image { w, h, px: met }, Fmt::Bc4, false, &ac1_name(&mname, m_skin, skin.map(|s| s.0)), true);
        let rp = self.unique_path(&dir, &format!("{mstem}_metalr"));
        let rp = self.put(files, &rp, &Image { w, h, px: rou }, Fmt::Bc4, false, &ac1_name(&mname, m_skin, skin.map(|s| s.0)), true);
        let out = Some((cp, mp, rp));
        self.metal_done.insert(key, out.clone());
        out
    }

    /// A multimap whose diffuse is one flat colour lying wholly under its
    /// tiled detail (alpha 0 everywhere): AC1 shows diffuse x detail, so the
    /// detail IS the surface - the S14's front splitter is a white
    /// Diffuser.dds under carbon_fiber2 at 140. As a Blue layer over the
    /// white base it came out white in game; here the detail becomes the
    /// base map itself, tiled. Returns (detail map path, multiplier, the
    /// diffuse colour, linear).
    pub fn flat_base_detail(&mut self, files: &mut Files, m: &Material, skin: Option<(&str, &Path)>) -> Option<(String, f32, [f32; 3])> {
        let (_, _, mult, textured) = self.tiled_detail(m, skin.map(|s| s.1), false)?;
        if !textured {
            return None;
        }
        let (img, _, _) = self.image(m.texture("txDiffuse")?, skin.map(|s| s.1))?;
        if colour_var(&img) > 0.0002 || img.px.chunks_exact(4).any(|c| c[3] >= 8) {
            return None;
        }
        let mu = mean(&img);
        let p = self.get(files, m.texture("txDetail")?, Role::Color, skin)?;
        Some((p, mult, [srgb_lin(mu[0]), srgb_lin(mu[1]), srgb_lin(mu[2])]))
    }

    /// The tiled-detail layer of a multimap material (`tiled_detail`):
    /// AC1 shows `diffuse x lerp(detail(uv x detailUVMultiplier), 1, diffuse
    /// alpha)`; EVO's layer blend `lerp(base, layer x base, w)` with the
    /// layer's colour map at UV scale = the multiplier, multiply mode and
    /// w = 1 - diffuse alpha gives exactly that over the un-detailed base
    /// map (`albedo` leaves the detail out when this applies). The detail
    /// normal map (txNormalDetail, strength detailNormalBlend) rides on the
    /// same layer. None when the detail is baked instead, or the diffuse
    /// alpha hides it everywhere.
    pub fn detail_layer(&mut self, files: &mut Files, m: &Material, skin: Option<(&str, &Path)>, paint: bool) -> Option<DetailLayer> {
        let (dimg, _, mult, textured) = self.tiled_detail(m, skin.map(|s| s.1), paint)?;
        // a fine detail (FINE_DETAIL): its mean colour, flat, no normal
        let fine = mult >= FINE_DETAIL;
        let textured = textured && !fine;
        let dname = m.texture("txDiffuse")?.to_string();
        let (img, _, _) = self.image(&dname, skin.map(|s| s.1))?;
        let (mut lo, mut hi) = (255u8, 0u8);
        for c in img.px.chunks_exact(4).step_by(3) {
            lo = lo.min(c[3]);
            hi = hi.max(c[3]);
        }
        if lo > 247 {
            return None;
        }
        // textured: the detail as the layer's colour map; flat: its colour
        // as the layer's constant (linear)
        let (map, colour) = if textured {
            (Some(self.get(files, m.texture("txDetail")?, Role::Detail(paint), skin)?), [1.0; 3])
        } else {
            let mu = mean(&dimg);
            (None, [srgb_lin(mu[0]), srgb_lin(mu[1]), srgb_lin(mu[2])])
        };
        let splat = if hi < 8 { None } else { Some(self.get(files, &dname, Role::Splat, skin)?) };
        let normal = if fine { None } else {
            m.texture("txNormalDetail").and_then(|n| self.get(files, n, Role::Normal, skin))
                .map(|p| (p, prop(m, "detailNormalBlend").unwrap_or(1.0).clamp(0.0, 1.0)))
        };
        Some(DetailLayer { map, colour, normal, mult: if fine { 1.0 } else { mult }, splat })
    }
}

/// Lay `d` as the material's Green layer: the colour multiplies the base
/// by the detail map; every other attribute has neither switch and stays as
/// the base has it; normals combine. Green: a layer no paint channel drives
/// (the converter's designs customise the primary channel only, which
/// recolours Red) that has the multiply switches Blue lacks.
pub fn apply_detail(s: &mut Msg, d: &DetailLayer) {
    // The Green layer: the UberVehicleMaterial's Blue layer has no
    // OverrideMultiply_* switches at all (Red and Green have 13 each), so a
    // Blue detail layer never multiplied: `setp` skipped the switch, the layer
    // left the colour as the base had it and only its weave normals showed.
    // The La Shush Old Man's ext_carbon (mid-grey diffuse x dark carbon at 45,
    // near black in AC1) drew white in the sun on the scuttle, mirrors and
    // rear panels (8 Nov 2026), as the S14's splitter had. Red is the paint
    // channel. ACECONV_DETAIL_LAYER=Red / Blue: a dev switch (do not ship).
    let l = std::env::var("ACECONV_DETAIL_LAYER").ok().filter(|v| v == "Red" || v == "Blue").unwrap_or_else(|| "Green".into());
    let l = l.as_str();
    let k = |n: &str| format!("{l}{n}");
    setp(s, &k("_Enable"), &[1.0]);
    // colour multiplies; every other attribute has neither flag, which
    // leaves it as the base has it (stock liveries rely on that: a layer
    // with neither flag does not touch the attribute)
    const ATTRS: [&str; 13] = ["BaseColor", "Roughness", "Metalness", "Reflectance", "AmbientOcclusion", "ClearCoat", "ClearCoatRoughness", "MicroShadows", "LightWrap", "Anisotropy", "MicroFiber", "Height", "Emissive"];
    for a in ATTRS {
        setp(s, &k(&format!("OverrideReplace_{a}")), &[0.0]);
        setp(s, &k(&format!("OverrideMultiply_{a}")), &[(a == "BaseColor") as u8 as f32]);
    }
    for a in ["Roughness", "Metalness", "Reflectance", "AmbientOcclusion", "ClearCoat", "ClearCoatRoughness", "MicroShadows", "LightWrap"] {
        setp(s, &k(&format!("_{a}")), &[1.0]);
    }
    setp(s, &k("_Basecolor"), &[d.colour[0], d.colour[1], d.colour[2], 1.0]);
    for f in ["Metalness", "Roughness", "AmbientOcclusion", "Opacity", "ClearCoat", "ClearCoatNormal", "ClearCoatRoughness", "Anisotropy", "Emissive", "DetailMask"] {
        setp(s, &k(&format!("_Has{f}Map")), &[0.0]);
    }
    setp(s, &k("_HasBaseColorMap"), &[d.map.is_some() as u8 as f32]);
    set_slot(s, &k("_BaseColorMap"), d.map.as_deref().unwrap_or(""));
    for uv in ["_UVscale", "_UVscaleNormal", "_UVscalePbr"] {
        setp(s, &k(uv), &[d.mult, d.mult]);
    }
    setp(s, &k("OverrideCombine_Normal"), &[1.0]);
    setp(s, &k("OverrideCombine_ClearCoatNormal"), &[0.0]);
    match &d.normal {
        Some((p, n)) => {
            set_slot(s, &k("_NormalMap"), p);
            setp(s, &k("_HasNormalMap"), &[1.0]);
            setp(s, &k("_NormalScale"), &[*n]);
        }
        None => setp(s, &k("_HasNormalMap"), &[0.0]),
    }
    let w = match l { "Red" => [1.0, 0.0, 0.0, 0.0], "Green" => [0.0, 1.0, 0.0, 0.0], _ => [0.0, 0.0, 1.0, 0.0] };
    match &d.splat {
        None => {
            setp(s, "Splatmap_UseConstant", &[1.0]);
            setp(s, "Splatmap_Constant", &w);
        }
        Some(p) => {
            set_slot(s, "SpatMap", p);
            setp(s, "Splatmap_UseConstant", &[0.0]);
            setp(s, "Splatmap_UVscale", &[1.0, 1.0]);
            setp(s, "Splatmap_Tighten", &[0.0]);
            setp(s, "Splatmap_UseVertexInsteadOfTexture", &[0.0]);
            setp(s, "Splatmap_AddVertexColor", &[0.0]);
        }
    }
}

// ------------------------------------------------------------ templates --

/// Where the templates come from: the generated `refmats` folder and the
/// cloned donor (already renamed to the mod id).
pub struct Templates {
    pub simple: Msg,
    /// `simple` on UberVehicleInteriorMaterial: every stock interior batch
    /// that is not glass / LED / mirror uses that shader, and the game
    /// throws "Interiors are missing car renderer cache" without it
    pub simple_int: Msg,
    pub emissive: Msg,
    pub glass_ext: Msg,
    pub glass_int: Msg,
    /// interior windscreen (VehicleGlassInterior, IsWindshield 1)
    pub windshield_int: Msg,
    pub lamp_glass: Msg,
    pub lamp: Msg,
    /// VehicleDisc (brake glow), bared to one plain base layer
    pub disc: Msg,
    /// the donor's disc as it is, for the donor's own disc mesh
    pub disc_stock: Msg,
    /// VehicleRim per slot, bared to one plain base layer
    pub rim: HashMap<RimSlot, Msg>,
}

fn load(p: &Path) -> Result<Msg> {
    let b = std::fs::read(p).map_err(|e| anyhow!("{}: {e}", p.display()))?;
    Msg::parse(&b)
}

fn donor_mat(files: &Files, id: &str, name: &str) -> Result<Msg> {
    let p = format!("content\\cars\\{id}\\materials\\{name}");
    let b = files.get(&p).ok_or_else(|| anyhow!("donor has no {p}"))?;
    Msg::parse(b)
}

impl Templates {
    pub fn load(refmats: &Path, files: &Files, id: &str) -> Result<Templates> {
        let mut lamp_glass = donor_mat(files, id, "EXT_LIGHTS_GLASS.material")?;
        let mut lamp = donor_mat(files, id, "EXT_LIGHTS_CHROME.material")?;
        // the donor's function masks / maps belong to the Abarth's lamps
        for m in [&mut lamp_glass, &mut lamp] {
            let names: Vec<String> = m.subs(5).iter().filter_map(|s| s.str(1)).collect();
            for n in names {
                if n.starts_with("Rain_") {
                    continue;
                }
                set_slot(m, &n, "");
            }
        }
        let plain = |name: &str| -> Result<Msg> {
            let p = format!("content\\cars\\{id}\\materials\\{name}");
            crate::donor::plain(files.get(&p).ok_or_else(|| anyhow!("donor has no {p}"))?)
        };
        let mut rim = HashMap::new();
        for (slot, f) in [(RimSlot::Rim, "EXT_RIM"), (RimSlot::Decal, "EXT_RIM_DECAL"), (RimSlot::Blur, "EXT_RIM_BLUR"), (RimSlot::BlurStatic, "EXT_RIM_BLUR_STATIC"), (RimSlot::DecalBlur, "EXT_RIM_DECAL_BLUR")] {
            rim.insert(slot, plain(&format!("{f}.material"))?);
        }
        // a disc on its own: AC1's pictures fit none of the stock one's
        let mut disc = donor_mat(files, id, "EXT_DISC.material")?;
        let disc_stock = disc.clone();
        disc.fields.retain(|f| !matches!(f.num, 20..=22));
        crate::donor::single(&mut disc);
        // the Abarth's own windscreen dirt / refraction masks follow its UVs
        let mut windshield_int = donor_mat(files, id, "INT_WINDSHIELD.material")?;
        for n in ["DRS_CustomizedMap", "Rain_RefractionMask"] {
            set_slot(&mut windshield_int, n, "");
        }
        Ok(Templates {
            simple: load(&refmats.join("simple_refmat.material"))?,
            simple_int: plain("INT_ELEC_BLANKING.material")?,
            emissive: load(&refmats.join("emi_refmat.material"))?,
            glass_ext: donor_mat(files, id, "EXT_WINDOWS.material")?,
            glass_int: donor_mat(files, id, "INT_WINDOWS.material")?,
            windshield_int,
            lamp_glass,
            lamp,
            disc,
            disc_stock,
            rim,
        })
    }
}

/// What one section's material is made from.
pub struct MatIn<'m> {
    pub kind: Kind,
    pub m: &'m Material,
    pub interior: bool,
    /// the skin (name, folder) whose textures replace the kn5's
    pub skin: Option<(&'m str, PathBuf)>,
    /// paint: metallic finish (from the skin name)
    pub metallic: bool,
    /// outside windows and brake discs: what their meshes show (`panes::seen`)
    pub seen: Option<crate::car::panes::Look>,
}

fn has(m: &Msg, name: &str) -> bool {
    crate::io::material::get_prop(m, name, 1).is_some()
}

fn setp(m: &mut Msg, name: &str, v: &[f32]) {
    // only parameters the template's shader has (stock materials of the
    // same shader are the whitelist)
    if has(m, name) {
        set_prop(m, name, v);
    }
}

/// The blend state: the `blendMode` property and the top-level f2 the game
/// renders by (the property alone changes nothing in game). Stock cars:
/// blendMode 2 (cut-out) with f2 1 on 545 of 546 materials, blendMode 1
/// (blended) with f2 2 on 639 of 640, opaque with no f2. A cut-out also
/// carries f9 2 and its alpha threshold in f10 (0.2 on most stock decals,
/// 0.1 to 0.3 on the rest). f9 is a float on every stock material (527
/// cut-outs at 2.0, none as an integer); written as an integer the game
/// skipped it and drew the cut-out half see-through as a screen-door
/// dither (La Shush Momentum Ice's windscreen banner)
fn set_blend(m: &mut Msg, mode: u8, cutoff: f32) {
    setp(m, "blendMode", &[mode as f32]);
    match mode {
        2 => {
            m.set_varint(2, 1);
            m.set_f32(9, 2.0);
            m.set_f32(10, cutoff);
        }
        1 => m.set_varint(2, 2),
        _ => m.remove(2),
    }
}

/// The `.material` bytes of one section.
pub fn build(files: &mut Files, tex: &mut Tex, t: &Templates, inp: &MatIn) -> Msg {
    let m = inp.m;
    let skin = inp.skin.as_ref().map(|(n, p)| (*n, p.as_path()));
    let diffuse = m.texture("txDiffuse").unwrap_or("").to_string();
    match inp.kind {
        // the driver looks out through stock clear glass whatever is painted outside
        Kind::Glass if inp.interior => t.glass_int.clone(),
        Kind::Glass => glass(&t.glass_ext, inp.seen.as_ref()),
        Kind::LampGlass => {
            // the stock lens (clear, refractive); the AC1 lens texture only
            // where it carries colour (black.dds lenses are reflection only)
            // VehicleGlass reads its colour from txDiffuse (HasBaseColorMap);
            // its Base_* slots hold the editor defaults on every stock lens
            let mut l = t.lamp_glass.clone();
            setp(&mut l, "HasBaseColorMap", &[0.0]);
            if let Some((img, _, _)) = tex.image(&diffuse, skin.map(|s| s.1)) {
                let mu = mean(&img);
                if mu[0].max(mu[1]).max(mu[2]) > 0.08 {
                    if let Some(p) = tex.get(files, &diffuse, Role::Color, skin) {
                        set_slot(&mut l, "txDiffuse", &p);
                        setp(&mut l, "HasBaseColorMap", &[1.0]);
                    }
                }
            }
            for n in ["Base_HasBaseColorMap", "Base_HasNormalMap", "HasNormalMap", "HasAmbientOcclusionMap", "Base_HasAmbientOcclusionMap", "Base_HasRoughnessMap", "HasOpacityMap", "ksHasNormalMap", "ksHasRoughnessMap"] {
                setp(&mut l, n, &[0.0]);
            }
            l
        }
        Kind::Lamp => {
            let glass = m.blend_mode == 1;
            let mut l = if glass { t.lamp_glass.clone() } else { t.lamp.clone() };
            if let Some(p) = tex.get(files, &diffuse, Role::Color, skin) {
                if glass {
                    // VehicleGlass: txDiffuse + HasBaseColorMap (see LampGlass)
                    set_slot(&mut l, "txDiffuse", &p);
                    setp(&mut l, "HasBaseColorMap", &[1.0]);
                } else {
                    set_slot(&mut l, "Base_BaseColorMap", &p);
                    setp(&mut l, "Base_HasBaseColorMap", &[1.0]);
                }
            }
            setp(&mut l, "Base_HasNormalMap", &[0.0]);
            setp(&mut l, "HasAmbientOcclusionMap", &[0.0]);
            setp(&mut l, "Base_HasAmbientOcclusionMap", &[0.0]);
            setp(&mut l, "Base_HasRoughnessMap", &[0.0]);
            setp(&mut l, "ksHasNormalMap", &[0.0]);
            setp(&mut l, "ksHasRoughnessMap", &[0.0]);
            if glass {
                // the template's slots are cleared: no flag may point at one
                for n in ["HasNormalMap", "HasOpacityMap", "HasRoughnessMap"] {
                    setp(&mut l, n, &[0.0]);
                }
            }
            l
        }
        Kind::GaugeGlass => t.glass_int.clone(),
        Kind::Emissive => {
            // emi_refmat: int_elec_blanking, already UberVehicleInteriorMaterial
            let mut e = t.emissive.clone();
            let cut = if m.alpha_tested { prop(m, "ksAlphaRef").unwrap_or(0.0).max(0.2) } else { 0.2 };
            let shape = tex.opacity(m, skin.map(|s| s.1)).filter(|(_, img)| (m.blend_mode == 1 || m.alpha_tested) && mean(img)[3] < 0.98).map(|x| x.0);
            let shaped = shape.is_some();
            // its picture is its light
            if let Some(p) = tex.get(files, &diffuse, Role::Glow(if shaped { (cut * 1000.0) as u32 } else { 0 }), skin) {
                set_slot(&mut e, "Base_BaseColorMap", &p);
            }
            let em = m.prop("ksEmissive").map(|p| p.v3[0].max(p.v3[1]).max(p.v3[2])).unwrap_or(1.0);
            // held to a stock screen's: at 4 a dash display bloomed at night, at 1
            // its colours washed out to white
            setp(&mut e, "Base_EmissiveIntensity", &[em.clamp(0.2, SCREEN_LIGHT)]);
            // RULE: a blended or alpha-tested AC1 screen part keeps its alpha
            // as a cut-out, as `generic` does for every other kind. This
            // branch had none, so rss_gtm_mercer_v8's Display_Icon (blend 1:
            // the fuel-low and lights icons and the display's text labels)
            // drew each icon as a solid rectangle over the dash display,
            // where its twin DISPLAY_ICON_2 on the same texture cut out
            // (21 Nov 2026, "wrong parts" in the interior)
            if let Some(name) = shape {
                if let Some(ap) = tex.get(files, name, Role::Alpha, skin) {
                    set_slot(&mut e, "Base_OpacityMap", &ap);
                    setp(&mut e, "Base_HasOpacityMap", &[1.0]);
                    setp(&mut e, "Base_Basecolor", &[0.0, 0.0, 0.0, 0.0]);
                    set_blend(&mut e, 2, cut);
                }
            }
            e
        }
        Kind::Disc => disc(files, tex, &t.disc, inp, &diffuse, skin),
        _ => generic(files, tex, if inp.interior { &t.simple_int } else { &t.simple }, inp, &diffuse, skin, None),
    }
}

/// The stock window's alpha and the darkest AC1 alpha, between which outside
/// glass goes from the stock tint to the stock dark one.
const CLEAR_GLASS: f64 = 0.4;
/// Stock dark glass (EXT_WINDOWS_2 of 11 cars, the BMW M2 among them): its
/// tint and OpacityOverride, against 0.24, 0.29, 0.31 at 0.3 on clear glass.
const DARK_TINT: f32 = 0.127;
const DARK_OPACITY: f32 = 0.85;

/// How dark outside glass is on the way from stock clear (0) to stock dark
/// (1), in twentieths. AC1 window glass is a near black film whose alpha is
/// what it covers; up to 0.4 it is clear glass (stock's OpacityOverride is
/// 0.3 to 0.4 too), 0.85 and over is as dark as stock glass gets.
pub fn glass_dark(seen: Option<&crate::car::panes::Look>) -> f32 {
    let a = seen.map(|l| l.level()).unwrap_or(0.0);
    let t = ((a - CLEAR_GLASS) / (DARK_OPACITY as f64 - CLEAR_GLASS)).clamp(0.0, 1.0);
    (t * 20.0).round() as f32 / 20.0
}

/// Outside window glass: the stock one, darkened where the mod's is darker,
/// the way stock cars do it: the tint and the opacity marked as its own, all
/// else (rain, dirt, reflections) from the common glass. Until 30 Dec 2026
/// the tint was written and not marked, and the game showed the common one.
/// Colour is left out: 1 window in 205 AC1 cars has any.
fn glass(tmpl: &Msg, seen: Option<&crate::car::panes::Look>) -> Msg {
    let mut g = tmpl.clone();
    let t = glass_dark(seen);
    if t > 0.0 {
        let to = |v: f32, dark: f32| v + (dark - v) * t;
        let c = crate::io::material::get_prop(&g, "Basecolor", 4).unwrap_or_else(|| vec![0.241, 0.295, 0.305, 0.235]);
        let o = crate::io::material::get_prop(&g, "OpacityOverride", 1).map(|v| v[0]).unwrap_or(0.3);
        setp(&mut g, "Basecolor", &[to(c[0], DARK_TINT), to(c[1], DARK_TINT), to(c[2], DARK_TINT), c[3]]);
        setp(&mut g, "OpacityOverride", &[to(o, DARK_OPACITY)]);
        for n in ["Basecolor", "OpacityOverride"] {
            crate::io::material::own_prop(&mut g, n);
        }
    }
    g
}

/// How bright (linear) a disc's face comes out: AC1 paints bare steel dark
/// (0.1 to 0.4 as painted on 90 of 98 materials) and adds the shine by
/// ksSpecular; an EVO metal is as bright as its picture, and at 0.03 it is a
/// black disc. Stock pictures are 0.45; less here, AC1's discs are the darker.
const DISC_FACE: f32 = 0.2;

/// The gain that brings a face of this mean brightness to `DISC_FACE`.
fn metal_gain(mean: f32) -> f32 {
    let m = mean.clamp(0.001, 0.999);
    (DISC_FACE * (1.0 - m) / (m * (1.0 - DISC_FACE))).clamp(1.0, 8.0)
}

/// A linear channel brightened by `gain` where dark, less where bright: 0 and
/// 1 stay, a gold hub does not wash out.
fn bare_metal(v: f32, gain: f32) -> f32 {
    gain * v / (1.0 + (gain - 1.0) * v)
}

/// A brake disc: the stock disc shader with AC1's own face, its blurred twin
/// (blended in by speed), its normal map and its glow. A disc drawn on a
/// see-through square (the FTruck Volvo FH's) keeps its shape as a cut-out.
/// Without `txGlow` the emissive map stays empty for `discs::Reach::glow`.
fn disc(files: &mut Files, tex: &mut Tex, tmpl: &Msg, inp: &MatIn, diffuse: &str, skin: Option<(&str, &Path)>) -> Msg {
    let m = inp.m;
    let mut d = tmpl.clone();
    let face = inp.seen.as_ref().map(|l| l.rgb().iter().copied().fold(0.0, f64::max) as f32).unwrap_or(0.2);
    let role = Role::Metal((metal_gain(srgb_lin(face)) * 10.0).round() as u32);
    match tex.get(files, diffuse, role, skin) {
        Some(p) => {
            set_slot(&mut d, "Base_BaseColorMap", &p);
            let blur = m.texture("txBlur").filter(|b| !b.is_empty()).and_then(|b| tex.get(files, b, role, skin)).unwrap_or(p);
            set_slot(&mut d, "Base_BaseColorMapBlur", &blur);
            setp(&mut d, "Base_HasBaseColorMapBlur", &[1.0]);
        }
        None => {
            setp(&mut d, "Base_HasBaseColorMap", &[0.0]);
            setp(&mut d, "Base_HasBaseColorMapBlur", &[0.0]);
            setp(&mut d, "Base_Basecolor", &[DISC_FACE, DISC_FACE, DISC_FACE, 1.0]);
        }
    }
    for n in ["Base_HasNormalMapBlur", "Base_HasRoughnessMapBlur", "Base_HasMetalnessMapBlur", "Base_HasAmbientOcclusionMapBlur", "Base_HasClearCoatNormalMapBlur"] {
        setp(&mut d, n, &[0.0]);
    }
    for n in ["SpatMap", "SplatMapBlur", "Scuff_IntensityMap", "Base_AnisotropyMap", "Base_MetalnessMap", "Base_RoughnessMap", "Base_AmbientOcclusionMap", "Base_NormalMap", "Base_ClearCoatNormalMap", "Base_EmissiveMap",
        "Base_NormalMapBlur", "Base_RoughnessMapBlur", "Base_MetalnessMapBlur", "Base_AmbientOcclusionMapBlur", "Base_ClearCoatNormalMapBlur"] {
        set_slot(&mut d, n, "");
    }
    for (slot, has, name) in [("Base_NormalMap", "Base_HasNormalMap", "txNormal"), ("Base_NormalMapBlur", "Base_HasNormalMapBlur", "txNormalBlur")] {
        if let Some(p) = m.texture(name).filter(|n| !n.is_empty()).and_then(|n| tex.get(files, n, Role::Normal, skin)) {
            set_slot(&mut d, slot, &p);
            setp(&mut d, has, &[1.0]);
            setp(&mut d, "Base_NormalScale", &[1.0]);
        }
    }
    // the stock glow map is a white mask (the shader tints it with the brake
    // temperature colour); AC1's txGlow is the coloured glow
    if let Some(g) = m.texture("txGlow").filter(|g| !g.is_empty()).and_then(|g| tex.get(files, g, Role::Mask, skin)) {
        set_slot(&mut d, "Base_EmissiveMap", &g);
    }
    if (m.blend_mode == 1 || m.alpha_tested) && inp.seen.as_ref().is_some_and(|l| l.mean() < 0.98) {
        if let Some(p) = tex.get(files, diffuse, Role::Cut(500), skin) {
            set_slot(&mut d, "Base_OpacityMap", &p);
            setp(&mut d, "Base_HasOpacityMap", &[1.0]);
            set_blend(&mut d, 2, 0.5);
        }
    }
    // stock: metalness 0.8, roughness 0.2 to 0.4, clear coat 0.25 on 18 of 73
    setp(&mut d, "Base_Metalness", &[0.8]);
    setp(&mut d, "Base_Roughness", &[pbr(m, Kind::Disc).rough.clamp(0.3, 0.45)]);
    setp(&mut d, "Base_ClearCoat", &[0.25]);
    d
}

/// One rim / rim-blur batch's material: the stock VehicleRim of that slot
/// (its Velocity / InverseVelocity / blend switches as stock), one plain
/// base layer carrying the AC1 rim's colour, normal and roughness maps.
pub fn build_rim(files: &mut Files, tex: &mut Tex, t: &Templates, m: &Material, skin: Option<(&str, PathBuf)>, slot: RimSlot) -> Msg {
    let kind = if matches!(slot, RimSlot::Rim | RimSlot::Decal) { Kind::Rim } else { Kind::RimBlur };
    let inp = MatIn { kind, m, interior: false, skin, metallic: false, seen: None };
    let sk = inp.skin.as_ref().map(|(n, p)| (*n, p.as_path()));
    let diffuse = m.texture("txDiffuse").unwrap_or("").to_string();
    let mut s = generic(files, tex, &t.rim[&slot], &inp, &diffuse, sk, Some(slot));
    if slot == RimSlot::Blur {
        // the blur disc is see-through where AC1's alpha (`opacity_slot`)
        // says so, whatever AC1's blend flag (stock: Red/Green/Blue_OpacityMap,
        // here the base layer's)
        if let Some((name, img)) = tex.opacity(m, sk.map(|x| x.1)) {
            if mean(&img)[3] < 0.98 {
                if let Some(ap) = tex.get(files, name, Role::Alpha, sk) {
                    set_slot(&mut s, "Base_OpacityMap", &ap);
                    setp(&mut s, "Base_HasOpacityMap", &[1.0]);
                }
            }
        }
        set_blend(&mut s, 1, 0.0);
        setp(&mut s, "UseBlend", &[1.0]);
    }
    s
}

fn generic(files: &mut Files, tex: &mut Tex, tmpl: &Msg, inp: &MatIn, diffuse: &str, skin: Option<(&str, &Path)>, rim: Option<RimSlot>) -> Msg {
    let m = inp.m;
    let mut s = tmpl.clone();
    let p = pbr(m, inp.kind);
    let mut base = [p.tint, p.tint, p.tint, 1.0];
    let multimap = m.texture("txDetail").is_some() && uses_detail(m);
    // ksDiffuse and ksAmbient both 0: AC1 lights none of the texture, the
    // surface draws black whatever txDiffuse holds (La Shush Street's
    // EXT_CARBON carries FLAT_NM.dds there: a normal map, lilac as colour)
    let unlit = prop(m, "ksDiffuse").unwrap_or(0.4) + prop(m, "ksAmbient").unwrap_or(0.3) < 0.01;
    // a reflective metal with a maps texture goes texel by texel (`reflective_metal`)
    let texel_cap = if shines(inp.kind) && !multimap && m.texture("txMaps").is_some() { reflective_metal(m, p.metal) } else { None };
    let mut metal_maps: Option<(String, String)> = None;
    let img = tex.image(diffuse, skin.map(|x| x.1)).map(|x| x.0);
    // a near-black texture with nothing drawn in it falls back to a flat
    // dark grey; one with detail keeps it (La Shush Street's intercooler.dds,
    // mean 0.003 with dark fins, came out a flat 0.18 that showed light grey
    // through the bonnet vent)
    match img.as_ref().filter(|_| !unlit) {
        Some(img) if { let mu = mean(img); mu[0].max(mu[1]).max(mu[2]) > 0.02 || multimap || colour_var(img) > 0.00002 } => {
            let flat = if inp.kind == Kind::Paint { None } else { tex.flat_base_detail(files, m, skin) };
            if let Some((dp, mult, mu)) = flat {
                set_slot(&mut s, "Base_BaseColorMap", &dp);
                setp(&mut s, "Base_HasBaseColorMap", &[1.0]);
                setp(&mut s, "Base_UVscale", &[mult, mult]);
                base = [mu[0] * p.tint, mu[1] * p.tint, mu[2] * p.tint, 1.0];
                // the detail normal tiles with it, unless AC1 has a real base normal
                let base_nm = m.texture("txNormal").and_then(|n| tex.get(files, n, Role::Normal, skin));
                if let (None, Some(dn)) = (base_nm, m.texture("txNormalDetail").and_then(|n| tex.get(files, n, Role::Normal, skin))) {
                    set_slot(&mut s, "Base_NormalMap", &dn);
                    setp(&mut s, "Base_HasNormalMap", &[1.0]);
                    setp(&mut s, "Base_UVscaleNormal", &[mult, mult]);
                    setp(&mut s, "Base_NormalScale", &[prop(m, "detailNormalBlend").unwrap_or(1.0).clamp(0.0, 1.0)]);
                }
            } else {
                let baked = texel_cap.and_then(|cap| tex.metal_bake(files, m, skin, p.dim, cap));
                let colour = match &baked {
                    Some((c, _, _)) => Some(c.clone()),
                    None => tex.albedo(files, m, skin, inp.kind == Kind::Paint).map(|x| x.0),
                };
                if let Some(path) = colour {
                    set_slot(&mut s, "Base_BaseColorMap", &path);
                    setp(&mut s, "Base_HasBaseColorMap", &[1.0]);
                }
                metal_maps = baked.map(|(_, mt, r)| (mt, r));
                if let Some(d) = tex.detail_layer(files, m, skin, inp.kind == Kind::Paint) {
                    apply_detail(&mut s, &d);
                }
            }
            if inp.kind == Kind::Paint {
                base = [1.0, 1.0, 1.0, 1.0];
            }
        }
        _ => {
            setp(&mut s, "Base_HasBaseColorMap", &[0.0]);
            base = if unlit { [0.02, 0.02, 0.02, 1.0] } else { [0.18, 0.18, 0.18, 1.0] };
        }
    }
    // a window print: its colours with no alpha (Role::Print)
    if inp.kind == Kind::Banner {
        if let Some(p) = tex.get(files, diffuse, Role::Print, skin) {
            set_slot(&mut s, "Base_BaseColorMap", &p);
            setp(&mut s, "Base_HasBaseColorMap", &[1.0]);
        }
    }
    // alpha cut-outs (decals, grilles), whatever the colour: a black texture
    // that is wholly transparent hides its mesh (La Shush Street's
    // OLD_MAN_LEMON_YELLOW bonnet stripes, alpha 0 under ksAlphaRef 0.5 in
    // its skin, showed as grey stripes when only bright textures got here);
    // a blended multimap's alpha is its detail mask; ksPerPixelMultiMap_AT
    // and the like cut by the normal map's (`opacity_slot`). Base_Basecolor alpha 0 as on 396 of
    // 400 stock cut-outs (ext_stickers.material): with alpha 1 the opacity
    // map did nothing in game, the stripes stayed and the texels AC1 cuts
    // away (light and vent edges, badges) showed as rainbow noise
    let own_alpha = opacity_slot(m) == "txDiffuse";
    if let Some((alpha, img)) = tex.opacity(m, skin.map(|x| x.1)) {
        if (!multimap || m.alpha_tested || !own_alpha) && (m.alpha_tested || m.blend_mode == 1) && mean(&img)[3] < 0.98 {
            let role = if inp.kind == Kind::Banner { Role::Cut((PRINT_ALPHA * 1000.0) as u32) } else { Role::Alpha };
            if let Some(ap) = tex.get(files, alpha, role, skin) {
                set_slot(&mut s, "Base_OpacityMap", &ap);
                setp(&mut s, "Base_HasOpacityMap", &[1.0]);
                base[3] = 0.0;
                // stock decals: blendMode 2, cut at 0.2 or AC1's ksAlphaRef
                // when higher; rim slots keep their stock template's state
                // (decals cut by f9 / f10 alone, the blur disc blended)
                if rim.is_none() {
                    // a window print: its hard map (Role::Cut) already keeps
                    // only the opaque texels, cut halfway between its 0 and 1
                    let cut = if inp.kind == Kind::Banner { 0.5 } else if m.alpha_tested { prop(m, "ksAlphaRef").unwrap_or(0.0).max(0.2) } else { 0.2 };
                    set_blend(&mut s, 2, cut);
                }
            }
        }
    }
    // ksPerPixelNM_UVMult tiles its maps diffuseMult / normalMult times
    // (Neonstride's front grille: one grill.dds X at 25, a fine mesh in
    // AC1, two big Xs across the grille in EVO without it). Every Base map
    // follows Base_UVscale while its Custom*UV switch is 0 (as on stock); the
    // normal map gets its own scale only when normalMult differs
    if m.shader.to_lowercase().contains("uvmult") {
        let dm = prop(m, "diffuseMult").filter(|v| *v > 0.0).unwrap_or(1.0);
        let nm = prop(m, "normalMult").filter(|v| *v > 0.0).unwrap_or(dm);
        setp(&mut s, "Base_UVscale", &[dm, dm]);
        if nm != dm {
            setp(&mut s, "Base_CustomNormalUV", &[1.0]);
            setp(&mut s, "Base_UVscaleNormal", &[nm, nm]);
        }
    }
    // CSP draws it as carbon (`csp_carbon`): EVO's stock carbon
    if let Some(scale) = prop(m, CSP_CARBON).filter(|_| rim.is_none() && inp.kind != Kind::Paint) {
        let colour = m.texture("txDetail").and_then(|d| tex.get(files, d, Role::Detail(false), skin));
        let normal = m.texture("txNormalDetail").and_then(|n| tex.get(files, n, Role::Normal, skin));
        apply_carbon(&mut s, scale, colour.as_deref().map(|c| (c, normal.as_deref())));
    }
    setp(&mut s, "Base_Basecolor", &base);
    // the damage shaders' txNormal is the dent map shown with damage
    let damage = m.shader.to_lowercase().contains("damage");
    if let Some(n) = m.texture("txNormal").filter(|_| !damage) {
        if let Some(np) = tex.get(files, n, Role::Normal, skin) {
            set_slot(&mut s, "Base_NormalMap", &np);
            setp(&mut s, "Base_HasNormalMap", &[1.0]);
            setp(&mut s, "Base_NormalScale", &[1.0]);
        }
    }
    let mut rough = p.rough;
    let mut metal = p.metal;
    match inp.kind {
        Kind::Paint => {
            // the stock paint finish (median of the stock .oemmultilayercolor
            // paints, e.g. the Mazda set: solid metalness 0, roughness 0.3,
            // clear coat 0.5..0.6, clear-coat roughness 0; metallic / mica
            // 0.85..0.9, 0.45, 0.7, 0); the AC1 maps' roughness is dropped
            // on paint (stock paint carries none)
            let (mm, rr, cc) = if inp.metallic { (0.85, 0.45, 0.7) } else { (0.0, 0.3, 0.55) };
            metal = mm;
            rough = rr;
            setp(&mut s, "Base_ClearCoat", &[cc]);
            setp(&mut s, "Base_ClearCoatRoughness", &[0.0]);
        }
        Kind::Disc => {
            metal = 0.9;
            rough = rough.max(0.45);
        }
        Kind::Rim | Kind::RimBlur => {
            // stock rim layers: metalness 0.9..0.95, clear coat 0.6..1,
            // clear-coat roughness 0.25..0.27. Decals keep AC1's own finish:
            // floored to 0.6, the S14's flat orange (255, 90, 0) wheel marker
            // turned dark red (metal tints its reflection, loses its diffuse)
            if !matches!(rim, Some(RimSlot::Decal | RimSlot::DecalBlur)) {
                metal = metal.max(0.6);
            }
            setp(&mut s, "Base_ClearCoat", &[0.6]);
            setp(&mut s, "Base_ClearCoatRoughness", &[0.27]);
        }
        _ => {}
    }
    // multimap: a baked roughness map (it replaces the scalar)
    if let Some(maps) = m.texture("txMaps") {
        let exp = prop(m, "ksSpecularEXP").unwrap_or(20.0);
        let spec = prop(m, "ksSpecular").unwrap_or(0.3);
        // quantised (exponent in 25 % steps, specular in 0.05 steps) so
        // materials sharing a maps texture share the roughness map
        let qe = 1.25f32.powf((exp.max(1.0).ln() / 1.25f32.ln()).round());
        let qs = (spec / 0.05).round() * 0.05;
        let role = Role::Rough((qe * 1000.0) as u32, (qs * 1000.0) as u32);
        // a reflective metal: not the highlight's map (its own, below, or the scalar)
        let shiny_metal = shines(inp.kind) && reflective_metal(m, p.metal).is_some();
        if inp.kind != Kind::RimBlur && inp.kind != Kind::Paint && !shiny_metal {
            if let Some(rp) = tex.get(files, maps, role, skin) {
                set_slot(&mut s, "Base_RoughnessMap", &rp);
                setp(&mut s, "Base_HasRoughnessMap", &[1.0]);
            }
        }
    }
    // a reflective metal baked texel by texel: its metalness and roughness
    // maps (a map replaces the scalar on stock: 494 of 645 metalness maps sit
    // on a 0 scalar; 1 leaves it right either way)
    if let Some((mt, r)) = &metal_maps {
        set_slot(&mut s, "Base_MetalnessMap", mt);
        setp(&mut s, "Base_HasMetalnessMap", &[1.0]);
        set_slot(&mut s, "Base_RoughnessMap", r);
        setp(&mut s, "Base_HasRoughnessMap", &[1.0]);
        metal = 1.0;
    }
    setp(&mut s, "Base_Roughness", &[rough]);
    setp(&mut s, "Base_Metalness", &[metal.clamp(0.0, 1.0)]);
    setp(&mut s, "Base_Reflectance", &[0.5]);
    s
}

/// An AC1 texture's name relative to the car folder, for the `.texture`
/// header's source path: `skins/<skin>/<name>` when the skin folder supplies
/// it, else `texture/<name>` (embedded in the kn5).
fn ac1_name(name: &str, from_skin: bool, skin: Option<&str>) -> String {
    match (from_skin, skin) {
        (true, Some(s)) => format!("skins/{s}/{name}"),
        _ => format!("texture/{name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_glass_is_marked_as_its_own_and_clear_glass_left_alone() {
        let mut stock = Msg::default();
        stock.set_str(20, "content\\cars\\common_assets\\materials\\EXT_WINDOWS.material");
        set_prop(&mut stock, "Basecolor", &[0.241, 0.295, 0.305, 0.235]);
        set_prop(&mut stock, "OpacityOverride", &[0.3]);
        let own = |m: &Msg| ["Basecolor", "OpacityOverride"].map(|n| crate::io::material::is_own(m, 21, n));
        let of = |a: f64| crate::car::panes::Look::flat(1.0, a);
        for clear in [None, Some(of(0.05)), Some(of(0.4))] {
            assert_eq!(glass(&stock, clear.as_ref()).encode(), stock.encode());
        }
        let g = glass(&stock, Some(&of(0.95)));
        let p = |n: &str, k: usize| crate::io::material::get_prop(&g, n, k).unwrap();
        assert_eq!((p("Basecolor", 4), p("OpacityOverride", 1)), (vec![0.127, 0.127, 0.127, 0.235], vec![0.85]));
        assert_eq!(own(&g), [true; 2]);
        // in between, in between
        let half = glass(&stock, Some(&of(0.625)));
        let o = crate::io::material::get_prop(&half, "OpacityOverride", 1).unwrap()[0];
        assert!((o - 0.575).abs() < 0.02, "{o}");
    }

    #[test]
    fn a_dark_disc_face_comes_up_and_a_gold_hub_does_not_wash_out() {
        // the RSS Mercer's disc: 0.19 as painted on the ring, gold (0.67) on the hub
        let g = metal_gain(srgb_lin(0.27));
        assert!((bare_metal(srgb_lin(0.27), g) - DISC_FACE).abs() < 0.01);
        assert!(bare_metal(srgb_lin(0.67), g) < 0.75);
        assert_eq!((bare_metal(0.0, g), bare_metal(1.0, g)), (0.0, 1.0));
        // a bright picture stays as it is, a black one is not blown up without end
        assert_eq!((metal_gain(0.5), metal_gain(0.0)), (1.0, 8.0));
    }

    #[test]
    fn a_light_map_is_black_where_nothing_is_lit() {
        let px = |c: [u8; 4], cut| { let g = glow_image(&Image { w: 1, h: 1, px: c.to_vec() }, cut); [g.px[0], g.px[1], g.px[2], g.px[3]] };
        // the Street's blue screen and the noise round its RS logo
        assert_eq!(px([4, 6, 16, 255], None), [0, 0, 0, 255]);
        assert_eq!(px([2, 0, 2, 255], None), [0, 0, 0, 255]);
        // what is lit keeps its colour
        assert_eq!(px([255, 255, 255, 255], None), [255, 255, 255, 255]);
        assert_eq!(px([120, 20, 20, 255], None), [120, 20, 20, 255]);
        // a dial number: all of it inside, nothing at its cut edge or outside
        assert_eq!(px([255, 255, 255, 255], Some(0.2)), [255, 255, 255, 255]);
        assert_eq!(px([255, 200, 0, 0], Some(0.2)), [0, 0, 0, 255]);
        assert!(px([255, 255, 255, 90], Some(0.2))[0] < 40);
    }

    #[test]
    fn roughness_law() {
        // sharp highlights are smooth, broad ones rough
        assert!(roughness(500.0, 1.0) < 0.3);
        assert!(roughness(10.0, 1.0) > 0.6);
        assert!(roughness(50.0, 0.05) > roughness(50.0, 1.0));
        assert_eq!(slug("rim blur_D.dds"), "rim_blur_d");
    }

    #[test]
    fn reflective_metal_follows_its_reflection() {
        let set = |m: &mut Material, k: &str, v: f32| m.props.push((k.into(), crate::ac1::kn5::Prop { value: v, v2: [v; 2], v3: [v; 3], v4: [v; 4] }));
        // the La Shush Old Man's ext_chrome: a weak broad highlight on a full reflection
        let mut c = mat("ext_chrome", "ksPerPixelMultiMap");
        for (k, v) in [("fresnelC", 0.5), ("fresnelMaxLevel", 1.0), ("ksSpecular", 0.1), ("ksSpecularEXP", 15.0), ("ksDiffuse", 0.15), ("ksAmbient", 0.0)] {
            set(&mut c, k, v);
        }
        let p = pbr(&c, Kind::Generic);
        assert!(p.rough <= CHROME_ROUGH && p.metal > 0.9 && p.tint == 1.0, "{} {} {}", p.rough, p.metal, p.tint);
        // a metal reflecting a little: capped at stock metal's roughness
        let mut b = mat("ext_bolts", "ksPerPixelMultiMap");
        for (k, v) in [("fresnelC", 0.5), ("fresnelMaxLevel", 0.4), ("ksSpecular", 0.1), ("ksSpecularEXP", 15.0)] {
            set(&mut b, k, v);
        }
        assert!(pbr(&b, Kind::Generic).rough <= METAL_ROUGH_MAX);
        // a metal with no reflection, and a dielectric, keep the highlight's roughness and their dimming
        let mut d = mat("ext_cast", "ksPerPixelMultiMap");
        for (k, v) in [("fresnelC", 0.5), ("fresnelMaxLevel", 0.1), ("ksSpecular", 0.1), ("ksSpecularEXP", 15.0), ("ksDiffuse", 0.15), ("ksAmbient", 0.0)] {
            set(&mut d, k, v);
        }
        assert!(reflective_metal(&d, metalness(&d)).is_none() && pbr(&d, Kind::Generic).tint < 0.5);
        let mut e = mat("ext_plastic", "ksPerPixelMultiMap");
        for (k, v) in [("fresnelC", 0.05), ("fresnelMaxLevel", 1.0)] {
            set(&mut e, k, v);
        }
        assert!(reflective_metal(&e, metalness(&e)).is_none());
        // only the generic parts: paint keeps its own finish
        assert!(pbr(&c, Kind::Paint).rough >= 0.2);
        // AC1's dimming is kept for the dull texels
        assert!(p.dim < 0.3);
    }

    #[test]
    fn metal_texels_follow_the_maps_blue() {
        // the Old Man's ext_chrome: fresnelC 0.5, ksSpecular 0.1 at 15, dimmed to 0.25
        let t = |rgb: f32| metal_texel(0.5, 0.95, 15.0, 0.1, 0.25, CHROME_ROUGH, rgb, rgb, rgb);
        // the exhaust (maps about white): metal, chrome-smooth, undimmed
        let (mt, r, k) = t(1.0);
        assert!(mt > 0.99 && r <= CHROME_ROUGH + 1e-6 && (k - 1.0).abs() < 1e-6, "{mt} {r} {k}");
        // the side panels (maps about 0.05): not metal, the highlight's roughness, AC1's dimming
        let (mt, r, k) = t(0.05);
        assert!(mt < 0.06 && r > 0.6 && k < 0.3, "{mt} {r} {k}");
        // the silencer (maps blue about 0.55, measured by area on the car): chrome
        let (mt, r, k) = t(0.55);
        assert!(mt > 0.99 && r <= CHROME_ROUGH + 1e-6 && k > 0.99, "{mt} {r} {k}");
        // in between it blends
        let (mt, r, _) = t(0.35);
        assert!(mt > 0.3 && mt < 0.8 && r < t(0.05).1, "{mt} {r}");
    }

    #[test]
    fn csp_carbon_marks_its_materials() {
        let secs = crate::car::fx::parse_csp("[Material_Carbon]\nMaterials = EXT_Carbon, EXT_Plastic\nDetailScale = 500\n[Material_Carbon_2]\nMaterials = INT_Carbon\n[Material_Metal_v2]\nMaterials = EXT_Mechanics\n");
        let mut mats: Vec<Material> = ["ext_carbon", "INT_Carbon", "EXT_Mechanics"].iter().map(|n| mat(n, "ksPerPixelMultiMap")).collect();
        assert_eq!(csp_carbon(&mut mats, &secs), vec!["ext_carbon 500".to_string(), "INT_Carbon 420".to_string()]);
        assert_eq!(prop(&mats[0], CSP_CARBON), Some(500.0));
        assert_eq!(prop(&mats[2], CSP_CARBON), None);
    }

    #[test]
    fn csp_detail_scale_overrides_the_kn5() {
        let secs = crate::car::fx::parse_csp("[Material_Metal_v2]\nMaterials = EXT_Mechanics, other\nDetailScale = 700\n[Material_InteriorPBRDetail]\nMaterials = EXT_Rim\nDetailNormalTexture = common/pbr.dds\nDetailScale = 15\n");
        let mut a = mat("EXT_Mechanics", "ksPerPixelMultiMap");
        a.textures.push(("txDetail".into(), "detail_engine.dds".into()));
        a.props.push(("detailUVMultiplier".into(), crate::ac1::kn5::Prop { value: 10.0, v2: [10.0; 2], v3: [10.0; 3], v4: [10.0; 4] }));
        let mut b = mat("EXT_Rim", "ksPerPixelMultiMap");
        b.textures.push(("txDetail".into(), "rim.dds".into()));
        let mut mats = vec![a, b];
        assert_eq!(csp_detail_scale(&mut mats, &secs), vec!["EXT_Mechanics 700".to_string()]);
        assert_eq!(prop(&mats[0], "detailUVMultiplier"), Some(700.0));
        assert_eq!(prop(&mats[1], "detailUVMultiplier"), None);
    }

    #[test]
    fn blend_state_is_what_the_game_reads() {
        // the top-level f2 / f9 / f10 follow the property, as on stock cars
        let mut m = Msg::default();
        set_prop(&mut m, "blendMode", &[0.0]);
        set_blend(&mut m, 2, 0.5);
        let m2 = Msg::parse(&m.encode()).unwrap();
        assert_eq!((m2.varint(2), m2.f32(9), m2.f32(10)), (Some(1), Some(2.0), Some(0.5)));
        assert_eq!(crate::io::material::get_prop(&m2, "blendMode", 1).unwrap(), vec![2.0]);
        set_blend(&mut m, 1, 0.0);
        assert_eq!(m.varint(2), Some(2));
        set_blend(&mut m, 0, 0.0);
        assert_eq!(m.varint(2), None);
    }

    #[test]
    fn the_normal_map_says_what_shows_where_ac1_reads_it_there() {
        let with = |shader: &str, nm: &str| Material { textures: vec![("txDiffuse".into(), "a.dds".into()), ("txNormal".into(), nm.into())], ..mat("bolts_at", shader) };
        for s in ["ksPerPixelNM", "ksPerPixelMultiMap_AT", "ksPerPixelMultiMap_AT_NMDetail"] {
            assert_eq!(opacity_slot(&with(s, "nm.dds")), "txNormal");
            assert_eq!(opacity_slot(&with(s, "")), "txDiffuse");
        }
        for s in ["ksPerPixelAT_NM", "ksPerPixelAT", "ksPerPixelNM_UVMult", "ksPerPixelNM_UV2", "ksPerPixelMultiMap", "ksBrakeDisc"] {
            assert_eq!(opacity_slot(&with(s, "nm.dds")), "txDiffuse");
        }
        // one black texel, the alpha of a 2 x 1 map
        let img = with_alpha(&Image { w: 1, h: 1, px: vec![9, 8, 7, 255] }, &Image { w: 2, h: 1, px: vec![128, 128, 255, 0, 128, 128, 255, 200] });
        assert_eq!((img.w, img.h, img.px), (2, 1, vec![9, 8, 7, 0, 9, 8, 7, 200]));
    }

    fn mat(name: &str, shader: &str) -> Material {
        Material { name: name.into(), shader: shader.into(), blend_mode: 0, alpha_tested: false, depth_mode: 0, props: vec![], textures: vec![] }
    }

    #[test]
    fn glass_is_told_by_its_look_when_the_name_does_not_say() {
        let mut h = Hints::default();
        // "Material #445" on DoorsWinds (wdts_nissan_skyline_hr34): a name that says nothing
        let door = mat("Material #445", "ksPerPixelReflection");
        assert_eq!(kind_of(&door, "DoorsWinds", false, false, false, &h), Kind::Generic);
        h.tinted.insert("material #445".into(), true);
        assert_eq!(kind_of(&door, "DoorsWinds", false, false, false, &h), Kind::Glass);
        // the same material inside is not decided by the outside
        assert_eq!(kind_of(&door, "DoorsWinds", false, false, true, &h), Kind::Generic);
        h.tinted.insert("redgl".into(), false);
        assert_eq!(kind_of(&mat("redgl", "ksPerPixelReflection"), "sm_57r", false, false, false, &h), Kind::LampGlass);
        // cockpit glass: a window by its size, instrument glass otherwise
        let int = mat("INT_glass", "ksPerPixelReflection_glass");
        assert_eq!(kind_of(&int, "door_inner", false, false, true, &h), Kind::GaugeGlass);
        h.panes.insert("door_inner".into());
        assert_eq!(kind_of(&int, "door_inner", false, false, true, &h), Kind::Glass);
        // a cover over the gauges hung outside the cockpit's node
        let cover = Material { blend_mode: 1, ..mat("glass", "ksPerPixelReflection") };
        assert_eq!(kind_of(&cover, "pribor_window", false, false, false, &h), Kind::Glass);
        h.gauges.insert("pribor_window".into());
        assert_eq!(kind_of(&cover, "pribor_window", false, false, false, &h), Kind::GaugeGlass);
        // words: a misspelt windscreen, Italian windows
        let blended = |n: &str| Material { blend_mode: 1, ..mat(n, "ksPerPixelReflection") };
        for n in ["EXT_WINDSHEILD", "vetri_laterali", "lexan"] {
            assert_eq!(kind_of(&blended(n), "x", false, false, false, &h), Kind::Glass, "{n}");
        }
    }

    #[test]
    fn disc_names() {
        let h = Hints::default();
        // library cases: ks_ford_mustang_2015 (DISC_xx/geo_disc_LF), ks_audi_r18 (WHEEL_LF/ar18_inner_lf on "Brakes"),
        // ks_maserati_250f (drum on EXT_Brake under WHEEL_xx, its rim node RIM_LF_brake on EXT_Rim)
        assert!(disc_like(&mat("EXT_Disc", "ksPerPixelNM"), "geo_disc_LF"));
        assert_eq!(kind_of(&mat("Brakes", "ksPerPixelMultiMap"), "ar18_inner_lf", true, false, false, &h), Kind::Disc);
        assert_eq!(kind_of(&mat("EXT_Brake__brake_D", "ksPerPixelNM_UVMult"), "RIM_LF_brake_SUB0", true, false, false, &h), Kind::Disc);
        assert_eq!(kind_of(&mat("EXT_Rim__Rim_D_png", "ksPerPixelNM_UVMult"), "RIM_LF_brake_SUB1", true, false, false, &h), Kind::Rim);
        // a tyre stays a tyre; a body-level brake-named part is not a disc by itself
        assert_eq!(kind_of(&mat("tyre_brake", "ksTyres"), "TYRE_LF", true, false, false, &h), Kind::Tyre);
        assert_eq!(kind_of(&mat("quattro_brakes", "ksCarPaintSimple"), "CALIPER_LF_MESH", false, false, false, &h), Kind::Generic);
        // a baked-livery body on a plain shader: only when nothing is car paint
        let mats = vec![mat("redbull_paint", "ksPerPixelMultiMap"), mat("redbull_carbon1", "ksPerPixelMultiMap"),
                        mat("redbull_decals", "ksPerPixelMultiMap"), mat("interior_body", "ksPerPixelMultiMap")];
        let mut h2 = Hints::default();
        h2.paint = paint_fallback(&mats, &h2);
        assert_eq!(h2.paint.iter().cloned().collect::<Vec<_>>(), vec!["redbull_paint".to_string()]);
        assert_eq!(kind_of(&mats[0], "body_sub0", false, false, false, &h2), Kind::Paint);
        assert_eq!(kind_of(&mats[0], "body_sub0", false, false, true, &h2), Kind::Generic);
        let with_paint = vec![mat("redbull_paint", "ksPerPixelMultiMap"), mat("body", "ksPerPixelMultiMap_damage_dirt")];
        assert!(paint_fallback(&with_paint, &h).is_empty());
        // "int_" inside Carpaint_Color is not an interior part (dthwsh RX-7)
        let rx7 = vec![mat("Carpaint_Color", "ksPerPixelMultiMap"), mat("INT_Carpaint", "ksPerPixelMultiMap")];
        assert_eq!(paint_fallback(&rx7, &h).into_iter().collect::<Vec<_>>(), vec!["carpaint_color".to_string()]);
        // colour from a skin-replaced detail layer (Street Car Pack R32)
        let mut r32 = mat("CAR_SHDR_001", "ksPerPixelMultiMap");
        r32.textures = vec![("txDiffuse".into(), "R32_AO_001.dds".into()), ("txDetail".into(), "metal_detail.dds".into())];
        let mut seat = mat("INT_SEAT_01", "ksPerPixelMultiMap");
        seat.textures = r32.textures.clone();
        let mut bolts = mat("bolts", "ksPerPixelMultiMap");
        bolts.textures = r32.textures.clone();
        let mut h3 = Hints::default();
        h3.skin_textures.insert("metal_detail.dds".into());
        let mut got: Vec<String> = paint_fallback(&[r32, seat, bolts, mat("BBS_lm_paint", "ksPerPixelMultiMap")], &h3).into_iter().collect();
        got.sort();
        assert_eq!(got, vec!["bbs_lm_paint".to_string(), "car_shdr_001".to_string()]);
    }
}

/// Decoded source images by the hash of their bytes, most recently used
/// last, held to `ACECONV_DECODE_CACHE_MB` (default 1024; 0 = off). One
/// conversion asked for the same few skin images thousands of times (the
/// RSS Mercer: 2347 decodes of 275 sources per pass, about 500 of its
/// 810 s), and the measuring pass decodes the same as the real one. Keyed
/// by content, so a hit is always the same pixels.
struct DecodeCache {
    entries: Vec<(u64, std::sync::Arc<Image>)>,
    bytes: usize,
}

static DECODE_CACHE: std::sync::Mutex<DecodeCache> = std::sync::Mutex::new(DecodeCache { entries: Vec::new(), bytes: 0 });

fn decode_cache_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| std::env::var("ACECONV_DECODE_CACHE_MB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1024) << 20)
}

fn decode_cache_get(h: u64) -> Option<Image> {
    let mut c = DECODE_CACHE.lock().ok()?;
    let i = c.entries.iter().position(|e| e.0 == h)?;
    let e = c.entries.remove(i);
    let img = (*e.1).clone();
    c.entries.push(e);
    Some(img)
}

fn decode_cache_put(h: u64, img: &Image) {
    let cap = decode_cache_cap();
    let size = img.px.len();
    if size > cap {
        return;
    }
    let Ok(mut c) = DECODE_CACHE.lock() else { return };
    if c.entries.iter().any(|e| e.0 == h) {
        return;
    }
    while c.bytes + size > cap && !c.entries.is_empty() {
        let old = c.entries.remove(0);
        c.bytes -= old.1.px.len();
    }
    c.entries.push((h, std::sync::Arc::new(img.clone())));
    c.bytes += size;
}
