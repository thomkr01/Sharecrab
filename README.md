# Sharecrab

Screenshots, screen recordings, GIFs and uploads for Windows, written in Rust. It can bring over
an existing ShareX setup (settings, hotkeys, destinations and history).

## Install

1. Download **Sharecrab-Setup.exe** (from this project's Releases page, or from a build's
   Artifacts on the Actions page).
2. Run it and press **Install**. It installs for your Windows user only, so no administrator is
   needed: the program goes to `%LOCALAPPDATA%\Programs\Sharecrab`, a Start menu shortcut is made
   (a desktop one if you tick it), and it's listed in **Settings › Apps**.
   You choose whether it starts with Windows and whether the Print Screen key goes to Sharecrab
   instead of Windows' Snipping Tool.
3. **Just run it** starts Sharecrab from the download without installing anything.

Running the setup again over an installed Sharecrab updates it; settings and pictures stay.

The download isn't code-signed, so Windows SmartScreen may say it doesn't recognise it the first
time: choose *More info › Run anyway*. To be sure the file is the one released, compare its SHA-256
fingerprint with the `.sha256` file beside it (and the release notes):

```
certutil -hashfile Sharecrab-Setup.exe SHA256
```

(or in PowerShell: `Get-FileHash Sharecrab-Setup.exe`). Sharecrab's own updater does this check by
itself and never starts a download whose fingerprint doesn't match.

## Uninstall

**Settings › Apps › Sharecrab › Uninstall** (or run `Sharecrab.exe --uninstall`). It puts back what
Sharecrab changed in Windows:

- taken off Startup apps;
- the Print Screen key given back to Windows, as it was before Sharecrab or Windows' default;
- sign-ins Sharecrab kept in Credential Manager removed;
- its shortcuts and its Settings › Apps entry removed, and the program deleted.

Your pictures and recordings (in `Documents\Sharecrab`) are never deleted. Settings and history
go too only if you tick that box.

Command line: `Sharecrab-Setup.exe --install --quiet` installs with the default choices;
`Sharecrab.exe --uninstall --quiet` uninstalls without asking (keeping settings and history).

## Build

Needs Rust (stable) on Windows:

```
cargo build --release
copy target\release\sharecrab.exe Sharecrab-Setup.exe
```

The program file is the installer: under a name containing "setup" (or with `--install`) it offers
to install itself; installed, it's the app.

GitHub: `.github/workflows/build.yml` builds it on every push and keeps Sharecrab-Setup.exe as the
run's artifact. To publish a version, create a release on GitHub (Releases › Draft a new release,
tag e.g. `v0.1.0`) and attach that Sharecrab-Setup.exe and its `.sha256`. Raise `version` in
Cargo.toml first: installed copies compare the release tag with their own version to offer the
update.

## Privacy

Sharecrab sends nothing about you. Like ShareX, it asks GitHub's public release list for a newer
version (once a day; can be turned off in Application settings › Updates) and keeps a local log in
Documents\Sharecrab\Logs. Uploads go only where you choose.

## Licence

Sharecrab is free software under the GNU General Public License, version 3 or later
([LICENSE](LICENSE)), the same licence as ShareX: anyone may use, change and share it, and shared
changes stay open too. It's built with open-source Rust crates under MIT, Apache-2.0,
BSD, Zlib and similar licences (each is listed with its licence in `Cargo.lock` and on crates.io).
