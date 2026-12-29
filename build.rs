//! Gives the Windows program its name, publisher and icon, so it shows as "Sharecrab" (not
//! "sharecrab.exe") in Task Manager's Startup apps, Explorer and the taskbar.

#[path = "build/resources.rs"]
mod resources;

/// Days since 1970-01-01 → (year, month, day) (Howard Hinnant's civil_from_days).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// CREDITS.md must list exactly the libraries of this build, with their licences, or the build stops.
fn licences() {
    use std::collections::BTreeSet;
    // What the answer comes from. As long as it is the same as at the last good check, that one holds.
    let crates = std::fs::read_dir("crates").unwrap().flatten().map(|e| e.path().join("Cargo.toml")).filter(|f| f.exists());
    let mut from: Vec<_> = ["Cargo.toml", "Cargo.lock", "CREDITS.md", "build.rs"].map(std::path::PathBuf::from).into_iter().chain(crates).collect();
    from.sort();
    let from: Vec<u8> = from.iter().flat_map(|f| std::fs::read(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).collect();
    let checked = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("licences-checked");
    if std::fs::read(&checked).is_ok_and(|last| last == from) {
        return;
    }
    // One list for both systems. The first build gets the other system's libraries for it (they
    // aren't compiled).
    let tree = std::process::Command::new(std::env::var("CARGO").unwrap())
        .args(["tree", "--locked", "-p", "sharecrab", "-p", "sharecrab-setup", "--all-features", "--target", "x86_64-pc-windows-msvc", "--target", "x86_64-unknown-linux-gnu", "-e", "normal,build", "--prefix", "none", "--no-dedupe", "-f", "{p}|{l}"])
        .output()
        .expect("cargo tree couldn't start");
    assert!(tree.status.success(), "cargo tree: {}", String::from_utf8_lossy(&tree.stderr));
    let tree = String::from_utf8(tree.stdout).unwrap();
    let used: BTreeSet<String> = tree
        .lines()
        .filter_map(|l| {
            let (package, licence) = l.split_once('|')?;
            // A folder after the name: Sharecrab itself, or its own stand-in crate.
            let from = package.split_once('(').map_or("http", |(_, s)| s);
            let mut words = package.split_whitespace();
            let (name, version) = (words.next()?, words.next()?.trim_start_matches('v'));
            (from.starts_with("http") || from.starts_with("proc-macro")).then(|| format!("{name} {version} {}", licence.replace(" / ", " OR ").replace('/', " OR ")))
        })
        .collect();
    let credits = std::fs::read_to_string("CREDITS.md").expect("CREDITS.md is missing");
    let listed: BTreeSet<String> = credits
        .lines()
        .filter_map(|l| {
            let mut cells = l.strip_prefix("| [")?.split(" | ");
            Some(format!("{} {} {}", cells.next()?.split(']').next()?, cells.next()?, cells.next()?))
        })
        .collect();
    let (new, old): (Vec<_>, Vec<_>) = (used.difference(&listed).collect(), listed.difference(&used).collect());
    assert!(new.is_empty() && old.is_empty(), "CREDITS.md doesn't match the libraries of this build. Not in it: {new:?}. No longer used: {old:?}.");
    std::fs::write(checked, from).unwrap();
}

/// The Windows program brings its licence texts itself, because its setup holds nothing else (src/sys/windows/texts.rs).
fn pack_texts() {
    use std::io::Write;
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for name in ["LICENSE", "CREDITS.md", "TRADEMARKS.md"] {
        println!("cargo:rerun-if-changed={name}");
        let text = std::fs::read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(&text).unwrap();
        std::fs::write(out.join(format!("{name}.z")), packed.finish().unwrap()).unwrap();
    }
}

fn main() {
    // CREDITS.md names every library of this build with its licence. Every download has it.
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=CREDITS.md");
    licences();
    // The GitHub repository updates come from (set by the GitHub build).
    println!("cargo:rerun-if-env-changed=SHARECRAB_REPO");
    // The version the publishing script names this build (its release tag).
    println!("cargo:rerun-if-env-changed=SHARECRAB_VERSION");
    // This version's release notes, for "What's new" after an update (set by the publishing script).
    println!("cargo:rerun-if-env-changed=SHARECRAB_NOTES");
    println!("cargo:rerun-if-changed=build.rs");
    // The About page's "Version: 0.1.0 · 1a2b3c4 · 02.12.2026": the last commit, and the day built
    // (taken again whenever the code changes).
    println!("cargo:rerun-if-changed=src");
    // A new commit changes the branch's ref (HEAD itself only names the branch).
    // (A file that isn't there would make every build start over.)
    for f in [".git/HEAD", ".git/packed-refs"].iter().filter(|f| std::path::Path::new(f).exists()) {
        println!("cargo:rerun-if-changed={f}");
    }
    // (git can put the ref into packed-refs and remove its file. The next commit makes the file again.)
    if let Some(r) = std::fs::read_to_string(".git/HEAD").ok().and_then(|h| h.trim().strip_prefix("ref: ").map(|r| format!(".git/{r}"))) {
        println!("cargo:rerun-if-changed={}", if std::path::Path::new(&r).exists() { &r } else { ".git/refs/heads" });
    }
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=SHARECRAB_COMMIT={commit}");
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0) as i64;
    let (y, m, d) = civil(days);
    println!("cargo:rustc-env=SHARECRAB_BUILT={d:02}.{m:02}.{y}");
    // The moment it was built, as GitHub writes times: a release published after it is newer.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (hh, mm, ss) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    println!("cargo:rustc-env=SHARECRAB_BUILT_AT={y}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    pack_texts();
    // The test build ("dev" profile) is named DevSharecrab; the release build, which the installer
    // installs, stays Sharecrab.
    let name = if std::env::var("PROFILE").as_deref() == Ok("release") { "Sharecrab" } else { "DevSharecrab" };
    // Number 2: the name that the key helper gets when it is set up (native.rs, `give_name`).
    let helper = format!(
        r#"2 VERSIONINFO
BEGIN
BLOCK "StringFileInfo" BEGIN BLOCK "000004b0" BEGIN
VALUE "FileDescription", "{name} hotkey helper"
VALUE "ProductName", "{name}"
VALUE "CompanyName", "Sharecrab"
END END
BLOCK "VarFileInfo" BEGIN VALUE "Translation", 0x0, 0x04b0 END
END
"#
    );
    resources::add(name, "sharecrab.exe", "assets/brand/icon.ico", &helper);
}
