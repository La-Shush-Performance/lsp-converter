use std::path::{Path, PathBuf};

/// The files a shipped exe carries inside itself (it has no source tree to
/// read them from): the UI, the legal files and the converter.
fn bundle() {
    let repo = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).parent().unwrap().to_path_buf();
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    // the UI: .html / .css / .js, its brand images (web/img) and its fonts
    // with their licences (web/fonts), nothing else (backups and stray files
    // stay out)
    let web = repo.join("web");
    fn walk(base: &Path, d: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut ents: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        ents.sort();
        for p in ents {
            if p.is_dir() {
                if p.file_name().map(|n| n != "__pycache__").unwrap_or(false) {
                    walk(base, &p, out);
                }
            } else if matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("html" | "css" | "js" | "png" | "webp" | "svg" | "woff2" | "txt")) {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                out.push((format!("web/{rel}"), p));
            }
        }
    }
    walk(&web, &web, &mut files);
    println!("cargo:rerun-if-changed={}", web.display());
    // the licence the version resource points at ("LICENSE.txt in this
    // application"), with the copyright notices, third-party notices and
    // credits the About page shows (web.rs serves them as /legal/...), and
    // the terms of use the first-start box asks to agree to
    for name in ["TERMS.md", "LICENSE.txt", "NOTICE.txt", "THIRD-PARTY-NOTICES.txt", "CREDITS.md"] {
        let p = repo.join(name);
        println!("cargo:rerun-if-changed={}", p.display());
        if p.is_file() {
            files.push((name.into(), p));
        } else {
            println!("cargo:warning=bundle: {name} is missing (THIRD-PARTY-NOTICES.txt: run tools/third-party-notices.ps1)");
        }
    }
    // the AC1 -> EVO converter (converter/, its own crate), built here.
    // ACECM_CONVERTER_BESIDE=1 (the release build) leaves it out: the zip has
    // aceconv.exe beside the app instead. An app that carries a second program
    // packed inside and writes it to disk to run it looks like a dropper to
    // antivirus: Microsoft's machine learning flagged the 31 Dec 2026 app as
    // "Wacatac.B!ml", most likely for this (nothing else in it had changed).
    println!("cargo:rerun-if-env-changed=ACECM_CONVERTER_BESIDE");
    let beside = std::env::var("ACECM_CONVERTER_BESIDE").map(|v| v == "1").unwrap_or(false);
    println!("cargo:rustc-env=ACECM_CONVERTER_BESIDE={}", if beside { "1" } else { "0" });
    if beside {
        // (nothing to bundle)
    } else if let Some(p) = converter(&repo) {
        // a run from the source tree (no unpacked bundle) finds it here
        println!("cargo:rustc-env=ACECM_CONVERTER_BUILT={}", p.display());
        files.push(("tools/aceconv.exe".into(), p));
    }
    let rev = repo.join("converter").join("UPSTREAM_REV");
    println!("cargo:rerun-if-changed={}", rev.display());
    let rev = std::fs::read_to_string(&rev).map(|s| s.trim().to_string()).unwrap_or_default();
    println!("cargo:rustc-env=ACECM_CONVERTER_REV={rev}");
    // the converter's fixes revision (aceconv::fixes): cars in the game
    // converted before it are marked "Update available"
    let fixes = repo.join("converter").join("FIXES");
    println!("cargo:rerun-if-changed={}", fixes.display());
    let fixes = std::fs::read_to_string(&fixes).map(|s| s.trim().to_string()).unwrap_or_default();
    println!("cargo:rustc-env=ACECM_CONVERTER_FIXES={fixes}");
    // the app's build stamp (UTC, to the minute, "2026-12-12T05:30Z"): the
    // update check at start-up compares it with the `lsp-build:` marker in
    // GitHub's latest release notes (14d-about.js). tools/release-build.ps1
    // sets LSP_BUILD_STAMP, so each release gets a new one; other builds take
    // the time this script last ran
    println!("cargo:rerun-if-env-changed=LSP_BUILD_STAMP");
    let built = std::env::var("LSP_BUILD_STAMP").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(utc_now);
    println!("cargo:rustc-env=ACECM_BUILT_AT={built}");
    // deflated: the UI shrinks ~4x
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut src = String::from("/// (path, deflated bytes, original size)\npub static FILES: &[(&str, &[u8], usize)] = &[\n");
    for (i, (rel, p)) in files.iter().enumerate() {
        use std::io::Write;
        let raw = std::fs::read(p).unwrap();
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&raw).unwrap();
        let blob = out_dir.join(format!("bundle_{i}.deflate"));
        std::fs::write(&blob, z.finish().unwrap()).unwrap();
        src += &format!("    ({rel:?}, include_bytes!({:?}), {}),\n", blob.to_string_lossy(), raw.len());
    }
    src += "];\n";
    std::fs::write(out_dir.join("bundle_files.rs"), src).unwrap();
}

/// The converter exe to bundle. ACECONV_EXE names a ready one; otherwise
/// converter/ is built with its own cargo run, its own target folder (beside
/// this build's) and its own .cargo/config.toml (static C runtime), so the
/// installed app needs no Visual C++ runtime for it. ACECM_NO_CONVERTER=1
/// skips it (the Convert page then says the converter is missing).
fn converter(repo: &Path) -> Option<PathBuf> {
    println!("cargo:rerun-if-env-changed=ACECONV_EXE");
    println!("cargo:rerun-if-env-changed=ACECM_NO_CONVERTER");
    if let Ok(p) = std::env::var("ACECONV_EXE") {
        let p = PathBuf::from(p);
        if p.is_file() {
            println!("cargo:rerun-if-changed={}", p.display());
            return Some(p);
        }
        println!("cargo:warning=bundle: ACECONV_EXE {} is not a file", p.display());
        return None;
    }
    if std::env::var("ACECM_NO_CONVERTER").map(|v| v == "1").unwrap_or(false) {
        println!("cargo:warning=bundle: ACECM_NO_CONVERTER=1 - built without the converter");
        return None;
    }
    let dir = repo.join("converter");
    if !dir.join("Cargo.toml").is_file() {
        println!("cargo:warning=bundle: converter/ is missing - built without the converter");
        return None;
    }
    for p in ["src", "Cargo.toml", "Cargo.lock", ".cargo", "data"] {
        println!("cargo:rerun-if-changed={}", dir.join(p).display());
    }
    // OUT_DIR = <target>/<profile>/build/<pkg>/out
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let target = out.ancestors().nth(4).map(|t| t.join("converter")).unwrap_or_else(|| out.join("converter"));
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = std::process::Command::new(cargo);
    cmd.args(["build", "--release", "--locked", "--bin", "aceconv"]).current_dir(&dir);
    // ⚠ this build script's own cargo environment must not leak in: the
    // encoded RUSTFLAGS would replace the converter's static-CRT flags, and
    // the per-package variables describe the app, not the converter
    for (k, _) in std::env::vars() {
        let drop = k == "CARGO_ENCODED_RUSTFLAGS" || k == "RUSTFLAGS" || k == "CARGO_TARGET_DIR" || k == "CARGO_MANIFEST_DIR"
            || k == "CARGO_MANIFEST_PATH" || k == "CARGO_MANIFEST_LINKS" || k.starts_with("CARGO_PKG_") || k.starts_with("CARGO_CFG_")
            || k.starts_with("CARGO_FEATURE_") || k.starts_with("DEP_")
            || matches!(k.as_str(), "OUT_DIR" | "TARGET" | "HOST" | "PROFILE" | "OPT_LEVEL" | "DEBUG" | "RUSTC" | "RUSTDOC" | "RUSTC_LINKER" | "CARGO_PRIMARY_PACKAGE");
        if drop {
            cmd.env_remove(&k);
        }
    }
    // after the clean-up above, which drops this build's own target dir
    cmd.env("CARGO_TARGET_DIR", &target);
    match cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => panic!("building the converter (converter/) failed: {s}"),
        Err(e) => panic!("could not run cargo for the converter: {e}"),
    }
    let exe = target.join("release").join(if cfg!(windows) { "aceconv.exe" } else { "aceconv" });
    if !exe.is_file() {
        panic!("the converter build made no {}", exe.display());
    }
    Some(exe)
}

/// The current UTC time as "YYYY-MM-DDTHH:MMZ" (no date crate in the build
/// dependencies: days since 1970 to a civil date, Howard Hinnant's method).
fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}Z", rem / 3600, rem % 3600 / 60)
}

fn main() {
    bundle();
    // ⚠ tauri-build embeds the icon but only watches its config file: a new
    // icon.ico alone would leave the exe with the old one
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
