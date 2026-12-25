//! Sign-ins and other secrets, in the desktop's password store.

use sharecrab_linux::secrets;

/// Keep (or with None forget) a secret.
pub fn keep(name: &str, token: Option<&str>) -> Result<(), String> {
    secrets::keep(name, token).map_err(|e| e.to_string())
}

/// A secret kept with `keep`.
pub fn kept(name: &str) -> Option<String> {
    secrets::kept(name).ok().flatten().filter(|t| !t.is_empty())
}

/// Whether a secret is kept. The person isn't asked for the store's password.
pub fn has(name: &str) -> bool {
    secrets::has(name).unwrap_or(false)
}
