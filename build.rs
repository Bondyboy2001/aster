//! Build-time set-up: which folder the web UI is embedded from, and a check
//! that pdfium is there for a release build.
//!
//! The UI is built separately (`npm run build` in `web/`, into `web/dist`).
//! When that folder is missing the binary embeds an empty folder instead and
//! serves a small placeholder page, so `cargo build` and `cargo test` never
//! need Node. pdfium is loaded at run time, not linked, so a missing library
//! never stops a build; a release build only warns, since `start.sh` fetches
//! it first.

use std::path::Path;

// Store each immutable script and style once in the binary, already encoded for Chrome.
// Skip re-compressing files whose destination is already up to date with the source mtime.
fn package(source: &Path, dest: &Path) -> std::io::Result<()> {
    use std::collections::HashSet;
    use std::fs;
    use std::io::Write;
    fs::create_dir_all(dest)?;
    let mut keep = HashSet::new();
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            keep.insert(entry.file_name());
            package(&path, &target)?;
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("js" | "mjs" | "css")
        ) {
            let gz_target = target.with_added_extension("gz");
            if let Some(name) = gz_target.file_name() {
                keep.insert(name.to_os_string());
            }
            let fresh = fs::metadata(&gz_target)
                .and_then(|d| Ok((d.modified()?, fs::metadata(&path)?.modified()?)))
                .is_ok_and(|(dm, sm)| dm >= sm);
            if !fresh {
                let mut compressed = flate2::write::GzEncoder::new(
                    fs::File::create(&gz_target)?,
                    flate2::Compression::default(),
                );
                compressed.write_all(&fs::read(&path)?)?;
                compressed.finish()?;
            }
        } else {
            keep.insert(entry.file_name());
            let fresh = fs::metadata(&target)
                .and_then(|d| Ok((d.modified()?, fs::metadata(&path)?.modified()?)))
                .is_ok_and(|(dm, sm)| dm >= sm);
            if !fresh {
                fs::copy(&path, &target)?;
            }
        }
    }
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        if !keep.contains(&entry.file_name()) {
            let p = entry.path();
            if entry.file_type()?.is_dir() {
                let _ = fs::remove_dir_all(p);
            } else {
                let _ = fs::remove_file(p);
            }
        }
    }
    Ok(())
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let dist = Path::new(&manifest).join("web/dist");
    let folder = if dist.join("index.html").is_file() {
        let packaged = Path::new(&std::env::var("OUT_DIR").unwrap()).join("packaged");
        package(&dist, &packaged).expect("package web UI");
        packaged
    } else {
        let empty =
            Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("no-web");
        std::fs::create_dir_all(&empty).expect("make the empty web folder");
        empty
    };
    println!("cargo:rustc-env=ASTER_WEB_DIST={}", folder.display());
    // Rebuild when the UI is built (or removed).
    println!("cargo:rerun-if-changed={}", dist.display());

    // The same path as `ocr::pdf::LIBRARY`.
    let ext = match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => "dylib",
        _ => "so",
    };
    let lib = Path::new(&manifest).join(format!("resources/pdfium/libpdfium.{ext}"));
    let real = std::fs::metadata(&lib).is_ok_and(|m| m.len() > 0);
    if !real && std::env::var("PROFILE").is_ok_and(|p| p == "release") {
        println!(
            "cargo:warning={} is missing; run `sh scripts/fetch-pdfium.sh`",
            lib.display()
        );
    }
    println!("cargo:rerun-if-changed={}", lib.display());
}
