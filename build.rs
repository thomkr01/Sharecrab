//! Gives the Windows program its name, publisher and icon, so it shows as "Sharecrab" (not
//! "sharecrab.exe") in Task Manager's Startup apps, Explorer and the taskbar.

fn icon_rgba(size: u32) -> Vec<u8> {
    // Same drawing as the tray icon (native::icon_rgba): a rounded square with a lens.
    let mut px = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let r = s * 0.22;
            let dx = (fx - s / 2.0).abs() - (s / 2.0 - r);
            let dy = (fy - s / 2.0).abs() - (s / 2.0 - r);
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let a = (0.5 - d).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let t = (fx + fy) / (2.0 * s);
            let mut c = [40.0 + 200.0 * t, 150.0 - 60.0 * t, 230.0 - 150.0 * t];
            let cd = ((fx - s / 2.0).powi(2) + (fy - s / 2.0).powi(2)).sqrt();
            if (cd - s * 0.25).abs() < s * 0.07 || cd < s * 0.12 {
                c = [255.0, 255.0, 255.0];
            }
            let i = ((y * size + x) * 4) as usize;
            px[i] = c[0] as u8;
            px[i + 1] = c[1] as u8;
            px[i + 2] = c[2] as u8;
            px[i + 3] = (a * 255.0) as u8;
        }
    }
    px
}

/// A .ico with 32-bit pictures at several sizes.
fn ico_bytes(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<Vec<u8>> = Vec::new();
    for &n in sizes {
        let rgba = icon_rgba(n);
        let mut b = Vec::new();
        // BITMAPINFOHEADER; the height counts the picture and its mask.
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(n as i32).to_le_bytes());
        b.extend_from_slice(&((n * 2) as i32).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&32u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 24]);
        for y in (0..n).rev() {
            for x in 0..n {
                let i = ((y * n + x) * 4) as usize;
                b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        let mask_row = n.div_ceil(32) * 4;
        b.extend(std::iter::repeat_n(0u8, (mask_row * n) as usize));
        images.push(b);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&n, img) in sizes.iter().zip(&images) {
        let side = if n >= 256 { 0 } else { n as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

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

fn main() {
    // The GitHub repository updates come from (set by the GitHub build).
    println!("cargo:rerun-if-env-changed=SHARECRAB_REPO");
    // The version the publishing script names this build (its release tag).
    println!("cargo:rerun-if-env-changed=SHARECRAB_VERSION");
    println!("cargo:rerun-if-changed=build.rs");
    // The About page's "Version: 0.1.0 · 1a2b3c4 · 02.12.2026": the last commit, and the day built
    // (taken again whenever the code changes).
    println!("cargo:rerun-if-changed=src");
    // A new commit changes the branch's ref (HEAD itself only names the branch).
    // (A file that isn't there would make every build start over.)
    for f in [".git/HEAD", ".git/packed-refs"].iter().filter(|f| std::path::Path::new(f).exists()) {
        println!("cargo:rerun-if-changed={f}");
    }
    if let Some(r) = std::fs::read_to_string(".git/HEAD").ok().and_then(|h| h.trim().strip_prefix("ref: ").map(str::to_string)) {
        println!("cargo:rerun-if-changed=.git/{r}");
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
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("sharecrab.ico");
    std::fs::write(&ico, ico_bytes(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
    // The test build ("dev" profile) is named DevSharecrab; the release build, which the installer
    // installs, stays Sharecrab.
    let name = if std::env::var("PROFILE").as_deref() == Ok("release") { "Sharecrab" } else { "DevSharecrab" };
    let mut res = winresource::WindowsResource::new();
    // GPUI imports TaskDialogIndirect from Windows Common Controls v6. Every screen's own scale.
    let manifest = out.join("Sharecrab.manifest");
    std::fs::write(&manifest, r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#).expect("Could not write the Windows application manifest");
    res.set_manifest_file(manifest.to_str().unwrap())
        .set_icon(ico.to_str().unwrap())
        .set("FileDescription", name)
        .set("ProductName", name)
        .set("CompanyName", "Sharecrab")
        .set("LegalCopyright", "Sharecrab")
        .set("OriginalFilename", "sharecrab.exe")
        // Number 2: the name that the key helper gets when it is set up (native.rs, `give_name`).
        .append_rc_content(&format!(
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
        ));
    res.compile().expect("Failed to embed the required Windows manifest and resources");
}
