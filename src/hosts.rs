//! Where uploads go. Each destination is one name in the list and one row in the table below it,
//! with all there is to know about it. For a new one, only the settings it keeps (settings.rs) and
//! the names in the tests below it change as well.

use crate::cloud;
use crate::settings::{Settings, Uploader};
use crate::upload::{by_page, read};
use serde::{Deserialize, Serialize};

crate::every::every! {
    /// In the order they are shown. (The names are in the settings file: one that is there keeps its name.)
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
    pub enum Service {
        #[default]
        Catbox,
        Litterbox,
        Imgur,
        Uguu,
        Vgyme,
        Dropbox,
        OneDrive,
        GoogleDrive,
        Custom,
    }
}

pub struct Info {
    pub label: &'static str,
    /// Its sign-in is kept under this name: with another one the person has to sign in again.
    pub short: &'static str,
    /// What the list of destinations says under the name.
    pub note: &'static str,
    /// What the page says once it's chosen.
    pub about: &'static str,
    /// What ShareX calls it, where it's chosen for images and where for files.
    pub sharex_image: Option<&'static str>,
    pub sharex_file: Option<&'static str>,
    pub sends: Sends,
}

pub enum Sends {
    Form(Form),
    /// Into the person's own account, after signing in.
    Account(Account),
}

/// A host that takes a file as a form.
pub struct Form {
    /// The form, or what is still to be set up for it.
    pub uploader: fn(&Settings) -> Result<Uploader, String>,
    /// What deletes the upload again, from its link and the server's answer.
    pub key: fn(&Settings, &Uploader, &str, &str) -> Option<String>,
    /// How each kind of these keys (what stands before the ":") deletes, given what stands after it.
    pub deletes: &'static [(&'static str, fn(&Settings, &str) -> Result<(), String>)],
    /// The server of its links, and why an upload there without a key can't be deleted.
    pub kept: Option<(&'static str, &'static str)>,
    /// Its settings on the page.
    pub asks: &'static [Ask],
}

pub enum Ask {
    Typed(Typed),
    Check { id: &'static str, text: &'static str, get: fn(&Settings) -> bool, set: fn(&mut Settings, bool) },
    OneOf { name: &'static str, of: &'static [&'static str], get: fn(&Settings) -> &str, set: fn(&mut Settings, String) },
    Says(&'static str),
    /// The way to the custom uploader's page.
    OwnUploader,
}

#[derive(Clone, Copy)]
pub struct Typed {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub hidden: bool,
    pub width: f32,
    pub get: fn(&Settings) -> &str,
    pub set: fn(&mut Settings, String),
}

/// A service with a sign-in (cloud.rs).
#[derive(Clone, Copy)]
pub struct Account {
    pub authorize: &'static str,
    /// What its sign-in page wants to be told besides the usual.
    pub also: &'static str,
    pub token: &'static str,
    pub scope: &'static str,
    /// Where the person registers an app, and what to set there.
    pub register: &'static str,
    pub how: &'static str,
    /// The key of that app, and its secret where there is one.
    pub app: Typed,
    pub secret: Option<Typed>,
    /// Takes the authorization, the file's name and the file. Gives a link anyone with it can open, and the file's id.
    pub upload: fn(&str, &str, Vec<u8>) -> Result<(String, String), String>,
    /// What stands before the id in the upload's delete key, and how the file is deleted by it.
    pub key: &'static str,
    pub delete: fn(&str, &str) -> Result<(u16, String), String>,
}

const LITTERBOX_TIMES: &[&str] = &["1h", "12h", "24h", "72h"];

impl Service {
    pub fn info(self) -> Info {
        match self {
            Service::Catbox => Info {
                label: "Catbox (no account, kept)",
                short: "Catbox",
                note: "No account, files are kept",
                about: "Files stay online; anyone with the link can see them.",
                sharex_image: None,
                sharex_file: None,
                sends: Sends::Form(Form {
                    uploader: |s| {
                        let mut arguments = vec![("reqtype".to_string(), "fileupload".to_string())];
                        if !s.catbox_userhash.trim().is_empty() {
                            arguments.push(("userhash".into(), s.catbox_userhash.trim().into()));
                        }
                        Ok(Uploader { name: "Catbox".into(), request_url: CATBOX.into(), file_form_name: "fileToUpload".into(), arguments, ..Default::default() })
                    },
                    key: |s, _, link, _| {
                        let file = link.rsplit('/').next().filter(|f| !f.is_empty() && !s.catbox_userhash.trim().is_empty());
                        file.map(|f| format!("catbox:{f}"))
                    },
                    deletes: &[("catbox", |s, id| match s.catbox_userhash.trim() {
                        "" => Err("Catbox needs the userhash it was uploaded with: paste it in Destination settings.".into()),
                        hash => catbox_delete(CATBOX, hash, id),
                    })],
                    kept: Some(("files.catbox.moe", "Catbox only deletes uploads made with a userhash (Destination settings)")),
                    asks: &[
                        Ask::Typed(Typed { id: "catbox-hash", name: "Userhash", hint: "optional", hidden: true, width: 270.0, get: |s| &s.catbox_userhash, set: |s, v| s.catbox_userhash = v }),
                        Ask::Says("The userhash of a free Catbox account. With it, uploads go into that account and Sharecrab can delete them. Without it, they can't be deleted."),
                    ],
                }),
            },
            Service::Litterbox => Info {
                label: "Litterbox (no account, temporary)",
                short: "Litterbox",
                note: "No account, files are temporary",
                about: "Files are deleted after the time you choose.",
                sharex_image: None,
                sharex_file: None,
                sends: Sends::Form(Form {
                    uploader: |s| {
                        let time = LITTERBOX_TIMES.iter().find(|t| **t == s.litterbox_time).copied().unwrap_or("24h");
                        Ok(Uploader {
                            name: "Litterbox".into(),
                            request_url: "https://litterbox.catbox.moe/resources/internals/api.php".into(),
                            file_form_name: "fileToUpload".into(),
                            arguments: vec![("reqtype".into(), "fileupload".into()), ("time".into(), time.into())],
                            ..Default::default()
                        })
                    },
                    key: |_, _, _, _| None,
                    deletes: &[],
                    kept: Some(("litter.catbox.moe", "Litterbox can't delete; the file goes away by itself")),
                    asks: &[Ask::OneOf { name: "Keep files for", of: LITTERBOX_TIMES, get: |s| &s.litterbox_time, set: |s, v| s.litterbox_time = v }],
                }),
            },
            Service::Imgur => Info {
                label: "Imgur (needs a Client ID)",
                short: "Imgur",
                note: "Needs a Client ID",
                about: "Needs a Client ID.",
                sharex_image: Some("Imgur"),
                sharex_file: None,
                sends: Sends::Form(Form {
                    // Same address and answer field the original uses (UploadersLib: api.imgur.com/3/upload, data.link).
                    uploader: |s| {
                        let id = if imgur_web(s) { IMGUR_WEB_ID } else { s.imgur_client_id.trim() };
                        if id.is_empty() {
                            return Err("Imgur needs a Client ID, and gives out no new ones: paste one you have in Destination settings, or switch on the unofficial way there.".into());
                        }
                        Ok(Uploader {
                            name: "Imgur".into(),
                            request_url: format!("{IMGUR}/upload"),
                            file_form_name: "image".into(),
                            headers: vec![("Authorization".into(), format!("Client-ID {id}"))],
                            url_template: "{json:data.link}".into(),
                            ..Default::default()
                        })
                    },
                    key: |s, _, _, answer| read("{json:data.deletehash}", answer).map(|h| format!("{}:{h}", if imgur_web(s) { "imgur-web" } else { "imgur" })),
                    deletes: &[
                        ("imgur", |s, id| match s.imgur_client_id.trim() {
                            "" => Err("Imgur needs the Client ID it was uploaded with: paste it in Destination settings.".into()),
                            own => imgur_delete(IMGUR, own, id),
                        }),
                        ("imgur-web", |_, id| imgur_delete(IMGUR, IMGUR_WEB_ID, id)),
                    ],
                    kept: None,
                    asks: &[
                        Ask::Typed(Typed { id: "imgur-id", name: "Client ID", hint: "paste your Imgur Client ID", hidden: false, width: 270.0, get: |s| &s.imgur_client_id, set: |s, v| s.imgur_client_id = v }),
                        Ask::Says("Imgur gives out no new Client IDs. One you made before still works here."),
                        Ask::Check { id: "imgur-unofficial", text: "Without a Client ID, use the one of Imgur's website (unofficial)", get: |s| s.imgur_unofficial, set: |s, v| s.imgur_unofficial = v },
                        Ask::Says("Imgur didn't give that ID to Sharecrab and can block it at any time. When Imgur refuses it, the file goes to Catbox and Sharecrab tells you."),
                    ],
                }),
            },
            Service::Uguu => Info {
                label: "Uguu (no account, 3 hours)",
                short: "Uguu",
                note: "No account, kept 3 hours",
                about: "Files are deleted after about 3 hours.",
                sharex_image: None,
                sharex_file: Some("Uguu"),
                sends: Sends::Form(Form {
                    // The original's Uguu address returns the link as plain text.
                    uploader: |_| Ok(Uploader { name: "Uguu".into(), request_url: "https://uguu.se/upload.php?output=text".into(), file_form_name: "files[]".into(), ..Default::default() }),
                    key: |_, _, _, _| None,
                    deletes: &[],
                    kept: Some(("uguu.se", "Uguu can't delete; the file goes away by itself")),
                    asks: &[],
                }),
            },
            Service::Vgyme => Info {
                label: "vgy.me (pictures)",
                short: "vgy.me",
                note: "Pictures only",
                about: "For pictures only.",
                sharex_image: Some("Vgyme"),
                sharex_file: None,
                sends: Sends::Form(Form {
                    uploader: |s| {
                        // With a vgy.me user key the picture goes into that account.
                        let key = Some(s.vgyme_user_key.trim()).filter(|k| !k.is_empty());
                        Ok(Uploader {
                            name: "vgy.me".into(),
                            request_url: "https://vgy.me/upload".into(),
                            arguments: key.map(|k| ("userkey".into(), k.into())).into_iter().collect(),
                            url_template: "{json:image}".into(),
                            delete_template: "{json:delete}".into(),
                            ..Default::default()
                        })
                    },
                    key: |_, u, _, answer| by_page(u, answer),
                    deletes: &[],
                    kept: None,
                    asks: &[],
                }),
            },
            Service::Dropbox => Info {
                label: "Dropbox (your account)",
                short: "Dropbox",
                note: "Your account",
                about: "Files go into your own Dropbox.",
                sharex_image: Some("Dropbox"),
                sharex_file: None,
                sends: Sends::Account(Account {
                    authorize: "https://www.dropbox.com/oauth2/authorize",
                    also: "&token_access_type=offline",
                    token: "https://api.dropboxapi.com/oauth2/token",
                    scope: "files.content.write sharing.write",
                    register: "https://www.dropbox.com/developers/apps/create",
                    how: "Create an app (Scoped access, App folder), add http://localhost:53682/ as a Redirect URI, tick files.content.write and sharing.write under Permissions, and paste its App key here.",
                    app: Typed { id: "cloud-Dropbox", name: "App key", hint: "", hidden: false, width: 330.0, get: |s| &s.dropbox_app_key, set: |s, v| s.dropbox_app_key = v },
                    secret: None,
                    upload: cloud::dropbox,
                    key: "dropbox",
                    delete: cloud::dropbox_delete,
                }),
            },
            Service::OneDrive => Info {
                label: "OneDrive (your account)",
                short: "OneDrive",
                note: "Your account",
                about: "Files go into your own OneDrive.",
                sharex_image: Some("OneDrive"),
                sharex_file: None,
                sends: Sends::Account(Account {
                    authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                    also: "",
                    token: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                    scope: "Files.ReadWrite.AppFolder offline_access",
                    register: "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade",
                    how: "Register an app (personal Microsoft accounts and work accounts), add the platform \"Mobile and desktop applications\" with the redirect http://localhost:53682/, and paste its Application (client) ID here.",
                    app: Typed { id: "cloud-OneDrive", name: "Application (client) ID", hint: "", hidden: false, width: 330.0, get: |s| &s.onedrive_client_id, set: |s, v| s.onedrive_client_id = v },
                    secret: None,
                    upload: cloud::onedrive,
                    key: "onedrive",
                    delete: |auth, id| cloud::delete_at("https://graph.microsoft.com/v1.0/me/drive/items", auth, id),
                }),
            },
            Service::GoogleDrive => Info {
                label: "Google Drive (your account)",
                short: "Google Drive",
                note: "Your account",
                about: "Files go into your own Google Drive.",
                sharex_image: Some("GoogleDrive"),
                sharex_file: None,
                sends: Sends::Account(Account {
                    authorize: "https://accounts.google.com/o/oauth2/v2/auth",
                    also: "&access_type=offline&prompt=consent",
                    token: "https://oauth2.googleapis.com/token",
                    scope: "https://www.googleapis.com/auth/drive.file",
                    register: "https://console.cloud.google.com/apis/credentials",
                    how: "Turn on the Google Drive API, create an OAuth client ID of the type \"Desktop app\", and paste its Client ID and Client secret here (for desktop apps Google doesn't treat that secret as secret).",
                    app: Typed { id: "cloud-Google Drive", name: "Client ID", hint: "", hidden: false, width: 330.0, get: |s| &s.gdrive_client_id, set: |s, v| s.gdrive_client_id = v },
                    secret: Some(Typed { id: "cloud-secret", name: "Client secret", hint: "", hidden: true, width: 330.0, get: |s| &s.gdrive_client_secret, set: |s, v| s.gdrive_client_secret = v }),
                    upload: cloud::google_drive,
                    key: "gdrive",
                    delete: |auth, id| cloud::delete_at("https://www.googleapis.com/drive/v3/files", auth, id),
                }),
            },
            Service::Custom => Info {
                label: "Custom uploader",
                short: "Custom uploader",
                note: "Your own server",
                about: "Your own server or service.",
                sharex_image: Some("CustomImageUploader"),
                sharex_file: Some("CustomFileUploader"),
                sends: Sends::Form(Form {
                    uploader: |s| {
                        if s.uploader.request_url.trim().is_empty() {
                            return Err("The custom uploader isn't set up yet: open Custom uploader settings.".into());
                        }
                        Ok(s.uploader.clone())
                    },
                    key: |_, u, _, answer| by_page(u, answer),
                    deletes: &[],
                    kept: None,
                    asks: &[Ask::OwnUploader],
                }),
            },
        }
    }

    pub fn label(self) -> &'static str {
        self.info().label
    }

    pub fn short(self) -> &'static str {
        self.info().short
    }
}

// ---------------------------------------------------------------- Imgur and Catbox

/// The Client ID of Imgur's own website. Imgur gave it to its site, not to Sharecrab, and can
/// block it: it's used only when `imgur_unofficial` is on and there's no Client ID of one's own.
pub const IMGUR_WEB_ID: &str = "d70305e7c3ac5c6";
const IMGUR: &str = "https://api.imgur.com/3";
const CATBOX: &str = "https://catbox.moe/user/api.php";

/// Do uploads to Imgur use the Client ID of its website?
pub fn imgur_web(s: &Settings) -> bool {
    s.imgur_unofficial && s.imgur_client_id.trim().is_empty()
}

fn catbox_delete(at: &str, hash: &str, file: &str) -> Result<(), String> {
    let (status, text) = cloud::answer(cloud::post(at).send_form([("reqtype", "deletefiles"), ("userhash", hash), ("files", file)]))?;
    if (200..300).contains(&status) && text.to_ascii_lowercase().contains("successfully deleted") {
        return Ok(());
    }
    if ["exist", "no such file", "not found"].iter().any(|none| text.to_ascii_lowercase().contains(none)) {
        return Err(format!("Catbox didn't find it. It {}", crate::faults::MAYBE_GONE));
    }
    Err(format!("Catbox answered {status} {}", text.trim().replace(hash, "\u{2026}").chars().take(200).collect::<String>()))
}

fn imgur_delete(at: &str, client: &str, id: &str) -> Result<(), String> {
    let request = cloud::agent().delete(format!("{at}/image/{id}")).config().http_status_as_error(false).build().header("User-Agent", "Sharecrab");
    let (status, text) = cloud::answer(request.header("Authorization", &format!("Client-ID {client}")).call())?;
    if (200..300).contains(&status) && read("{json:success}", &text).as_deref() == Some("true") {
        return Ok(());
    }
    // Not Imgur's whole answer: it repeats the delete key.
    Err(match status {
        404 => format!("Imgur didn't find it. It {}", crate::faults::MAYBE_GONE),
        _ => format!("Imgur answered {status}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upload::{remove, tests::serve};

    /// These stand in people's settings files.
    #[test]
    fn stored_names_stay() {
        let names = Service::ALL.map(|s| serde_json::to_value(s).unwrap());
        assert_eq!(names, ["Catbox", "Litterbox", "Imgur", "Uguu", "Vgyme", "Dropbox", "OneDrive", "GoogleDrive", "Custom"]);
    }

    /// A delete key finds one destination only, and those with a sign-in keep it under one name each.
    #[test]
    fn each_key_is_its_own() {
        let keys = |s: Service| match s.info().sends {
            Sends::Form(f) => f.deletes.iter().map(|d| d.0).collect(),
            Sends::Account(a) => vec![a.key],
        };
        let mut all: Vec<_> = Service::ALL.into_iter().flat_map(keys).collect();
        all.sort_unstable();
        assert_eq!(all, ["catbox", "dropbox", "gdrive", "imgur", "imgur-web", "onedrive"], "they stand in the history");
    }

    #[test]
    fn deleting() {
        let mut s = Settings { service: Service::Imgur, imgur_unofficial: true, ..Default::default() };
        let (at, asked) = serve(200, r#"{"data":true,"success":true,"status":200}"#);
        imgur_delete(&at, IMGUR_WEB_ID, "h1").unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("DELETE /image/h1 ") && asked.contains(IMGUR_WEB_ID), "{asked}");
        for (status, text) in [(404, ""), (403, r#"{"data":{"request":"/3/image/h1"}}"#), (200, r#"{"success":false}"#), (200, "<html>")] {
            let (at, asked) = serve(status, text);
            let e = imgur_delete(&at, IMGUR_WEB_ID, "h1").unwrap_err();
            assert!(!e.contains("h1"), "the key stays out of messages: {e}");
            asked.join().unwrap();
        }
        assert!(remove(&s, "imgur:h1").unwrap_err().contains("Client ID"), "one's own ID is gone");
        assert!(remove(&s, "catbox:a.png").unwrap_err().contains("userhash"));
        s.imgur_client_id = "abc".into();
        assert!(!imgur_web(&s));
        let (at, asked) = serve(200, "Files successfully deleted.");
        catbox_delete(&at, "hash9", "a.png").unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.ends_with("reqtype=deletefiles&userhash=hash9&files=a.png"), "{asked}");
        let (at, asked) = serve(200, "Wrong user hash9");
        assert!(!catbox_delete(&at, "hash9", "a.png").unwrap_err().contains("hash9"));
        asked.join().unwrap();
        let (at, asked) = serve(412, "File doesn't exist?");
        assert!(catbox_delete(&at, "hash9", "a.png").unwrap_err().contains(crate::faults::MAYBE_GONE));
        asked.join().unwrap();
        for key in ["nonsense", "page:https://x.test", ":x"] {
            assert!(remove(&s, key).unwrap_err().contains("isn't one Sharecrab knows"), "{key}");
        }
    }
}
