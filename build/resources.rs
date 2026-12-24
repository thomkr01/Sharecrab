//! What Windows shows of a program file: its name, version and icon. For the program and its setup.

/// (`more`: other resources.)
pub fn add(name: &str, file: &str, icon: &str, more: &str) {
    println!("cargo:rerun-if-changed={icon}");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut res = winresource::WindowsResource::new();
    // The version in the file's properties: the one the program shows (main.rs, `VERSION`), not
    // Cargo.toml's, which stays as it is from release to release.
    let version = std::env::var("SHARECRAB_VERSION").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    // As four numbers too: "v1.2.3" and "1.2-beta4" give 1.2.3.0 and 1.2.0.0.
    let mut numbers = version.trim_start_matches('v').split('-').next().unwrap_or_default().split('.').map(|n| n.parse::<u16>().unwrap_or(0));
    let numbers = (0..4).fold(0, |all, _| all << 16 | u64::from(numbers.next().unwrap_or(0)));
    for of in [winresource::VersionInfo::FILEVERSION, winresource::VersionInfo::PRODUCTVERSION] {
        res.set_version_info(of, numbers);
    }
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
        .set_icon(icon)
        .set("FileVersion", &version)
        .set("ProductVersion", &version)
        .set("FileDescription", name)
        .set("ProductName", name)
        .set("CompanyName", "Sharecrab")
        .set("LegalCopyright", "Sharecrab")
        .set("OriginalFilename", file)
        .append_rc_content(more);
    res.compile().expect("Failed to embed the required Windows manifest and resources");
}
