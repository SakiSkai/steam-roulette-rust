//! Build script: stamps the Windows version resource into the exe and exposes
//! the effective release version to the code as `SGT_VERSION`.
//!
//! No external crates. Version precedence:
//! 1. `SGT_VERSION` env var (set by CI to the computed release version),
//! 2. the Cargo.toml package version — CI writes the fourth release component
//!    back as semver build metadata (`0.1.0+N`), which is folded into the
//!    dotted 4-part form here, so a `git pull` keeps local builds consistent
//!    with published releases,
//! 3. the newest git tag (`git describe`) as a last-resort fallback.
//! The VERSIONINFO resource is compiled with the Windows SDK's rc.exe when
//! present; if it is missing the build still succeeds (the resource is cosmetic
//! metadata).

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=SGT_VERSION");
    println!("cargo:rerun-if-changed=build.rs");
    // Keep the local (git-describe) fallback fresh across commits.
    println!("cargo:rerun-if-changed=.git/HEAD");

    let version = std::env::var("SGT_VERSION")
        .ok()
        .map(|v| v.trim().trim_start_matches('v').to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            // CI may have written the 4th component as semver build metadata
            // ("0.1.0+N"); fold it back into the dotted 4-part form.
            let pkg = env!("CARGO_PKG_VERSION");
            match pkg.split_once('+') {
                Some((base, meta))
                    if !base.is_empty()
                        && !meta.is_empty()
                        && meta.chars().all(|c| c.is_ascii_digit()) =>
                {
                    Some(format!("{base}.{meta}"))
                }
                _ => (!pkg.is_empty()).then(|| pkg.to_string()),
            }
        })
        .or_else(git_tag_version)
        .unwrap_or_else(|| "0.0.0".to_string());
    println!("cargo:rustc-env=SGT_VERSION={version}");

    #[cfg(windows)]
    stamp_version_resource(&version);
}

/// Newest git tag without its leading `v`, e.g. `v0.1.0.11` -> `0.1.0.11`.
/// Last-resort fallback for local builds when no other version source exists.
fn git_tag_version() -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["describe", "--tags", "--abbrev=0"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let tag = String::from_utf8(out.stdout).ok()?.trim().to_string();
    let v = tag.trim_start_matches('v');
    if v.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        Some(v.to_string())
    } else {
        None
    }
}

#[cfg(windows)]
fn stamp_version_resource(version: &str) {
    // Numeric FILEVERSION/PRODUCTVERSION from the dotted version string.
    let mut nums: Vec<String> = version
        .split('.')
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .take(4)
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