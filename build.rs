//! Build script: stamps the Windows version resource into the exe and exposes
//! the package version to the code as `SGT_VERSION`.
//!
//! `Cargo.toml` is the ONLY source of truth for the product version: the
//! version here is `CARGO_PKG_VERSION` (the `[package].version` field), which
//! release-please bumps deterministically from Conventional Commits. No
//! environment override, no run number, no fallbacks — that is what keeps the
//! exe version resource, Cargo.lock, git tags and GitHub releases in sync.
//!
//! The VERSIONINFO resource is compiled with the Windows SDK's rc.exe when
//! present; if it is missing the build still succeeds (the resource is
//! cosmetic metadata).
//!
//! Numeric FILEVERSION/PRODUCTVERSION use the four-component form
//! `MAJOR.MINOR.PATCH.0` (Cargo versions are three components; the fourth is
//! always 0). The string ProductVersion carries the plain semantic version.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");

    let version = env!("CARGO_PKG_VERSION").to_string();
    println!("cargo:rustc-env=SGT_VERSION={version}");

    #[cfg(windows)]
    stamp_version_resource(&version);
}

#[cfg(windows)]
fn stamp_version_resource(version: &str) {
    // Numeric FILEVERSION/PRODUCTVERSION: MAJOR.MINOR.PATCH.0
    let mut nums: Vec<String> = version
        .split('.')
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .take(3)
        .map(str::to_string)
        .collect();
    while nums.len() < 4 {
        nums.push("0".into());
    }
    let file_version = nums.join(",");

    // Language 0x0409 = English (United States), codepage 0x04B0 = 1200 (UTF-16).
    let rc = format!(
        r#"1 VERSIONINFO
FILEVERSION {file_version}
PRODUCTVERSION {file_version}
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "SakiSkai\0"
            VALUE "FileDescription", "Steam Roulette - random Steam game launcher\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "SteamRouletteRust\0"
            VALUE "OriginalFilename", "SteamRouletteRust.exe\0"
            VALUE "ProductName", "Steam Roulette\0"
            VALUE "ProductVersion", "{version}\0"
            VALUE "LegalCopyright", "MIT License\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );

    let out_dir = match std::env::var("OUT_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };
    let rc_path = out_dir.join("steamroulette.rc");
    let res_path = out_dir.join("steamroulette.res");
    if std::fs::write(&rc_path, rc).is_err() {
        println!("cargo:warning=failed to write version resource script; skipping");
        return;
    }
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=Windows SDK rc.exe not found; skipping version resource");
        return;
    };
    match std::process::Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
    {
        Ok(status) if status.success() => {
            // link.exe accepts the .res as a plain linker input.
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(status) => println!("cargo:warning=rc.exe failed ({status}); skipping version resource"),
        Err(e) => println!("cargo:warning=failed to run rc.exe: {e}"),
    }
}

/// Locate the newest `rc.exe` under the Windows SDK bin directory.
#[cfg(windows)]
fn find_rc_exe() -> Option<PathBuf> {
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut best: Option<(String, PathBuf)> = None;
    if let Ok(entries) = std::fs::read_dir(&kits) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("x64").join("rc.exe");
            if candidate.is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if best.as_ref().is_none_or(|(b, _)| name > *b) {
                    best = Some((name, candidate));
                }
            }
        }
    }
    best.map(|(_, path)| path)
}
