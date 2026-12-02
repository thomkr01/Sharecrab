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

fn main() {
    // The GitHub repository updates come from (set by the GitHub build).
    println!("cargo:rerun-if-env-changed=SHARECRAB_REPO");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("sharecrab.ico");
    std::fs::write(&ico, ico_bytes(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap())
        .set("FileDescription", "Sharecrab")
        .set("ProductName", "Sharecrab")
        .set("CompanyName", "Sharecrab")
        .set("LegalCopyright", "Sharecrab")
        .set("OriginalFilename", "sharecrab.exe");
    // A missing resource compiler shouldn't stop the build; the program then has no icon.
    if let Err(e) = res.compile() {
        println!("cargo:warning=Windows icon and name not added: {e}");
    }
}
