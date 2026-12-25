//! Where a link can be shared. Each service is one name in the list and one row in the table below it.

use crate::hosts::Typed;
use crate::settings::{percent, Settings};
use serde::{Deserialize, Serialize};

crate::every::every! {
    /// The link-sharing services. Adapted from ShareX (URLSharingServices), changed for Rust.
    /// (The names are in the settings file: one that is there keeps its name. They are ShareX's too.)
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
    pub enum ShareService {
        #[default]
        Email,
        Facebook,
        Reddit,
        Pinterest,
        Tumblr,
        LinkedIn,
        StumbleUpon,
        Delicious,
        VK,
        Pushbullet,
        GoogleImageSearch,
        BingVisualSearch,
        Custom,
    }
}

pub struct Info {
    pub label: &'static str,
    pub shares: Shares,
    /// What the person fills in for it, in the menu.
    pub asks: Option<Typed>,
}

pub enum Shares {
    /// Opens this address, with the link where {url} is.
    Page(&'static str),
    /// The same with the person's own address.
    OwnPage(fn(&Settings) -> &str),
    /// Sends it, without a page.
    Sends(fn(&Settings, &str) -> Result<(), String>),
}

impl ShareService {
    pub fn info(self) -> Info {
        let page = |label, at| Info { label, shares: Shares::Page(at), asks: None };
        match self {
            ShareService::Email => page("E-mail", "mailto:?body={url}"),
            ShareService::Facebook => page("Facebook", "https://www.facebook.com/sharer/sharer.php?u={url}"),
            ShareService::Reddit => page("Reddit", "https://www.reddit.com/submit?url={url}"),
            ShareService::Pinterest => page("Pinterest", "https://pinterest.com/pin/create/button/?url={url}&media={url}"),
            ShareService::Tumblr => page("Tumblr", "https://www.tumblr.com/widgets/share/tool?canonicalUrl={url}"),
            ShareService::LinkedIn => page("LinkedIn", "https://www.linkedin.com/sharing/share-offsite/?url={url}"),
            ShareService::StumbleUpon => page("StumbleUpon (closed; goes to Mix)", "https://www.stumbleupon.com/submit?url={url}"),
            ShareService::Delicious => page("Delicious (closed)", "https://del.icio.us/save?v=5&noui&jump=close&url={url}"),
            ShareService::VK => page("VK", "https://vk.com/share.php?url={url}"),
            ShareService::Pushbullet => Info { label: "Pushbullet (needs an access token)", shares: Shares::Sends(pushbullet), asks: Some(Typed { id: "pushbullet", name: "Access token", hint: "Pushbullet access token", hidden: true, width: 260.0, get: |s| &s.pushbullet_token, set: |s, v| s.pushbullet_token = v }) },
            ShareService::GoogleImageSearch => page("Google image search", "https://lens.google.com/uploadbyurl?url={url}"),
            ShareService::BingVisualSearch => page("Bing visual search", "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{url}"),
            ShareService::Custom => Info { label: "Custom address", shares: Shares::OwnPage(|s| &s.share_custom), asks: Some(Typed { id: "share-custom", name: "Address", hint: "https://example.com/share?u={url}", hidden: false, width: 260.0, get: |s| &s.share_custom, set: |s, v| s.share_custom = v }) },
        }
    }

    pub fn label(self) -> &'static str {
        self.info().label
    }

    /// ShareX's import name (URLSharingServiceDestination).
    pub fn from_sharex(name: &str) -> Option<ShareService> {
        ShareService::ALL.into_iter().find(|s| format!("{s:?}").eq_ignore_ascii_case(name))
    }

    /// Share `url`: by the address that `open` gets, or by sending it.
    pub fn share(self, s: &Settings, url: &str, open: impl FnOnce(&str)) -> Result<(), String> {
        let page = match self.info().shares {
            Shares::Page(at) => at,
            Shares::OwnPage(at) => at(s),
            Shares::Sends(send) => return send(s, url),
        };
        let u = percent(url);
        let page = page.replace("{url}", &u).replace("$url$", &u);
        if page.trim().is_empty() {
            return Err("set the custom address first (in the After upload tasks menu)".into());
        }
        open(&page);
        Ok(())
    }
}

fn pushbullet(s: &Settings, url: &str) -> Result<(), String> {
    if s.pushbullet_token.trim().is_empty() {
        return Err("Pushbullet needs your access token (in the After upload tasks menu)".into());
    }
    let body = serde_json::json!({"type": "link", "title": "Sharecrab", "url": url}).to_string();
    crate::cloud::agent().post("https://api.pushbullet.com/v2/pushes")
        .header("Access-Token", s.pushbullet_token.trim())
        .header("Content-Type", "application/json")
        .send(body.as_bytes())
        .map_err(|e| e.to_string())?
        .status()
        .is_success()
        .then_some(())
        .ok_or("Pushbullet sent the link on to another address")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sharing a link: each of the services gets the link, made safe for an address;
    /// a custom address takes it where {url} is; Pushbullet sends instead of opening a page.
    #[test]
    fn share_addresses() {
        use ShareService as S;
        let url = "https://files.catbox.moe/a b.png?x=1&y=2";
        let enc = "https%3A%2F%2Ffiles.catbox.moe%2Fa%20b.png%3Fx%3D1%26y%3D2";
        let mut s = Settings { share_custom: "https://example.com/share?u={url}&v=$url$".into(), ..Default::default() };
        let address = |svc: S, s: &Settings| {
            let mut at = String::new();
            svc.share(s, url, |a| at = a.into()).map(|_| at)
        };
        for svc in S::ALL.into_iter().filter(|v| *v != S::Pushbullet) {
            let a = address(svc, &s).unwrap();
            assert!(a.contains(enc) && !a.contains("url}") && !a.contains('$'), "{svc:?}: {a}");
        }
        assert!(address(S::Pushbullet, &s).unwrap_err().contains("access token"));
        assert_eq!(address(S::Email, &s).unwrap(), format!("mailto:?body={enc}"));
        assert_eq!(address(S::Pinterest, &s).unwrap(), format!("https://pinterest.com/pin/create/button/?url={enc}&media={enc}"));
        s.share_custom = " ".into();
        assert!(address(S::Custom, &s).unwrap_err().contains("custom address"));
        assert_eq!(S::from_sharex("Email"), Some(S::Email));
        assert_eq!(S::from_sharex("BingVisualSearch"), Some(S::BingVisualSearch));
        assert_eq!(Settings::default().share_service, S::Email, "ShareX's default");
    }

    /// These stand in people's settings files.
    #[test]
    fn stored_names_stay() {
        let names = ShareService::ALL.map(|s| serde_json::to_value(s).unwrap());
        assert_eq!(names, ["Email", "Facebook", "Reddit", "Pinterest", "Tumblr", "LinkedIn", "StumbleUpon", "Delicious", "VK", "Pushbullet", "GoogleImageSearch", "BingVisualSearch", "Custom"]);
    }
}
