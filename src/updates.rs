//! Checking for a newer Sharecrab the way ShareX does (ShareX.HelpersLib GitHubUpdateChecker):
//! ask GitHub's public API for the project's latest release (api.github.com/repos/<owner>/<repo>/
//! releases/latest, or the list when test versions are wanted), compare its version, and offer the
//! release's Sharecrab-Setup.exe. Only that request is made: GitHub sees an ordinary visit from this
//! PC with "Sharecrab/<version>" as the program name, nothing else is sent. Downloading happens only
//! when the person says so; the setup then updates Sharecrab (settings and pictures stay).

use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// The release's setup program, when it has one.
    pub setup: Option<String>,
    /// Its SHA-256 fingerprint file ("<setup>.sha256"), when the release has one.
    pub checksum: Option<String>,
    pub notes: String,
    pub prerelease: bool,
}

/// The repository releases come from: the setting, else the one the GitHub build named, else the
/// project's own (Cargo.toml's `repository`).
pub fn repository(s: &crate::settings::Settings) -> Option<String> {
    let built = option_env!("SHARECRAB_REPO").filter(|r| !r.trim().is_empty()).unwrap_or(env!("CARGO_PKG_REPOSITORY"));
    let r = if s.update_repo.trim().is_empty() { built.to_string() } else { s.update_repo.trim().to_string() };
    let r = r.trim_start_matches("https://github.com/").trim_end_matches('/').to_string();
    (r.split('/').count() == 2 && !r.starts_with('/') && !r.ends_with('/')).then_some(r)
}

/// "v1.2.3" / "1.2" as numbers.
fn numbers(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse::<u64>().ok()).collect()
}

/// `a` is newer than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    let (x, y) = (numbers(a), numbers(b));
    for i in 0..x.len().max(y.len()) {
        let (p, q) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if p != q {
            return p > q;
        }
    }
    false
}

fn release_from(v: &serde_json::Value) -> Option<Release> {
    let tag = v["tag_name"].as_str()?;
    // As ShareX picks: the setup for this PC's processor ("setup-x64.exe", "setup-arm64.exe"),
    // else the plain "setup.exe".
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let assets: Vec<(String, String)> = v["assets"]
        .as_array()
        .map(|list| list.iter().filter_map(|a| Some((a["name"].as_str()?.to_ascii_lowercase(), a["browser_download_url"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let pick = |end: &str| assets.iter().find(|(n, _)| n.ends_with(end)).map(|(_, u)| u.clone());
    let setup = pick(&format!("setup-{arch}.exe")).or_else(|| pick("setup.exe"));
    let checksum = setup.as_ref().and_then(|u| {
        let name = u.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        pick(&format!("{name}.sha256"))
    });
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        page: v["html_url"].as_str().unwrap_or("").to_string(),
        setup,
        checksum,
        notes: v["body"].as_str().unwrap_or("").chars().take(4000).collect(),
        prerelease: v["prerelease"].as_bool().unwrap_or(false),
    })
}

/// The newest release of `repo` (test versions too when `pre`).
pub fn latest(repo: &str, pre: bool) -> Result<Release, String> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().new_agent();
    let url = if pre { format!("https://api.github.com/repos/{repo}/releases?per_page=10") } else { format!("https://api.github.com/repos/{repo}/releases/latest") };
    let mut resp = agent
        .get(&url)
        .header("User-Agent", &format!("Sharecrab/{}", env!("CARGO_PKG_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&resp.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let r = if pre { v.as_array().and_then(|a| a.iter().find(|r| !r["draft"].as_bool().unwrap_or(false))).and_then(release_from) } else { release_from(&v) };
    r.ok_or_else(|| "no release found".into())
}

/// A newer release than this program, if there is one.
pub fn check(s: &crate::settings::Settings) -> Result<Option<Release>, String> {
    let repo = repository(s).ok_or("no GitHub repository set (Application settings \u{203A} Updates)")?;
    let r = latest(&repo, s.check_prerelease)?;
    Ok(newer(&r.version, env!("CARGO_PKG_VERSION")).then_some(r))
}

/// Check at start (after a minute, so starting stays quick) and then every 24 hours, as ShareX
/// checks at start-up and periodically.
pub fn start(shared: std::sync::Arc<crate::tasks::Shared>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        loop {
            let s = shared.settings();
            if s.auto_check_update && repository(&s).is_some() {
                match check(&s) {
                    Ok(Some(r)) => {
                        crate::applog::line(&format!("Update available: {} ({})", r.version, r.page));
                        shared.send(crate::tasks::Event::UpdateAvailable(Box::new(r)));
                    }
                    Ok(None) => crate::applog::line("Update check: Sharecrab is up to date."),
                    Err(e) => crate::applog::line(&format!("Update check failed: {e}")),
                }
            }
            std::thread::sleep(Duration::from_secs(24 * 3600));
        }
    });
}

/// The fingerprint in a .sha256 file: the first 64 hex digits ("HASH" or "HASH  name"), small letters.
pub fn expected_sha256(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.trim_start_matches('\u{feff}');
    (word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit())).then(|| word.to_ascii_lowercase())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Download the release's setup into the temp folder and start it (it shows its install window).
pub fn download_and_run(r: &Release) -> Result<(), String> {
    let url = r.setup.as_ref().ok_or("this release has no Sharecrab-Setup.exe")?;
    let to = std::env::temp_dir().join(format!("Sharecrab-Setup-{}.exe", r.version));
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).build().new_agent();
    let mut resp = agent.get(url).header("User-Agent", &format!("Sharecrab/{}", env!("CARGO_PKG_VERSION"))).call().map_err(|e| e.to_string())?;
    let bytes = resp.body_mut().with_config().limit(500 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    if bytes.len() < 4096 || &bytes[..2] != b"MZ" {
        return Err("the download isn't a Windows program".into());
    }
    // The release's fingerprint must match: a damaged or swapped file is never started.
    if let Some(sum_url) = &r.checksum {
        let mut s = agent.get(sum_url).header("User-Agent", &format!("Sharecrab/{}", env!("CARGO_PKG_VERSION"))).call().map_err(|e| e.to_string())?;
        let text = s.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let want = expected_sha256(&text).ok_or("the release's .sha256 file can't be read")?;
        let got = sha256_hex(&bytes);
        if got != want {
            crate::applog::line(&format!("Update {} refused: SHA-256 {got}, the release says {want}", r.version));
            return Err(format!("the download doesn't match the release's SHA-256 fingerprint (got {got}, expected {want}); nothing was started"));
        }
        crate::applog::line(&format!("Update {} SHA-256 checked: {got}", r.version));
    }
    std::fs::write(&to, &bytes).map_err(|e| e.to_string())?;
    std::process::Command::new(&to).spawn().map_err(|e| e.to_string())?;
    crate::applog::line(&format!("Update {} downloaded and started: {}", r.version, to.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("v1.0", "0.9.9"));
        assert!(newer("1.0.1", "1.0"));
        assert!(!newer("1.0.0", "1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn fingerprints() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let h = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert_eq!(expected_sha256(&format!("{h}\r\n")).as_deref(), Some(sha256_hex(b"abc").as_str()));
        assert_eq!(expected_sha256(&format!("{h}  Sharecrab-Setup.exe\n")).as_deref(), Some(sha256_hex(b"abc").as_str()));
        assert_eq!(expected_sha256("not a hash"), None);
    }

    #[test]
    fn repository_names() {
        let mut s = crate::settings::Settings::default();
        s.update_repo = "https://github.com/someone/sharecrab/".into();
        assert_eq!(repository(&s).as_deref(), Some("someone/sharecrab"));
        s.update_repo = "nonsense".into();
        assert_eq!(repository(&s), None);
        s.update_repo.clear();
        assert_eq!(repository(&s).as_deref(), Some("thomkr01/Sharecrab"), "the project's own");
    }

    /// The same request ShareX makes, against ShareX's own public repository: its latest
    /// release is read, with a version and its setup program.
    #[test]
    fn reads_a_real_release() {
        match latest("ShareX/ShareX", false) {
            Ok(r) => {
                eprintln!("ShareX's latest release: {} {:?} {}", r.version, r.setup, r.page);
                assert!(!numbers(&r.version).is_empty(), "{r:?}");
                assert!(r.setup.is_some_and(|u| u.to_ascii_lowercase().contains("setup") && u.to_ascii_lowercase().ends_with(".exe")));
            }
            // No internet here: nothing to check.
            Err(e) => eprintln!("GitHub not reachable: {e}"),
        }
    }
}
