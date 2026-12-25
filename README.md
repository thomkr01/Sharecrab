<h1 align="center"><img src="docs/images/banner.svg" alt="Sharecrab: capture, edit and share your screen" width="100%"></h1>

<p align="center">
  Screenshots, screen recordings, GIFs and uploads for Windows and Linux, written in Rust.<br>
  It can bring over an existing ShareX setup (settings, hotkeys, destinations and history).
</p>

<p align="center">
  <a href="https://github.com/thomkr01/Sharecrab/releases/latest/download/Sharecrab-Setup.exe"><img src="docs/images/download.svg" alt="Download for Windows" width="380"></a>
  <a href="https://github.com/thomkr01/Sharecrab/releases/latest"><img src="docs/images/download-linux.svg" alt="Download for Linux" width="380"></a>
</p>

<p align="center">
  <a href="https://github.com/thomkr01/Sharecrab/releases/latest"><img src="https://img.shields.io/github/v/release/thomkr01/Sharecrab?style=for-the-badge&amp;label=version&amp;color=0b7c80" alt="Latest version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0-2f5fe4?style=for-the-badge" alt="Licence: GPL-3.0"></a>
  <a href="#install"><img src="https://img.shields.io/badge/platform-Windows_%7C_Linux_x64-7a4bea?style=for-the-badge" alt="Platform: Windows and Linux, x64"></a>
</p>

<p align="center">
  <a href="#install">Install</a> · <a href="#capturing">Capturing</a> · <a href="#editing">Editing</a> · <a href="#pictures-and-videos">Viewer</a> · <a href="#privacy">Privacy</a> · <a href="#build">Build</a>
</p>

![The Gallery with the latest captures](docs/images/gallery.png)

- **Capture** the full screen, a window, a region or a long page that scrolls. Record the screen as
  a video or a GIF. Read the text in a picture.
- **Edit** a picture: arrows, boxes, text, numbered steps, blur, pixelate, redact and crop.
- **Upload** to Catbox, Litterbox, Imgur, Uguu, vgy.me, Dropbox, OneDrive, Google Drive or your own
  server. Nothing is uploaded until you choose it.
- **Find it again** in the Gallery and the History, which stay on your PC.
- **Choose your colours**: 21 themes, each with a dark and a light look.

## Install

### Windows

1. Download **Sharecrab-Setup.exe** (from this project's Releases page, or from a build's
   Artifacts on the Actions page).
2. Run it and press **Install**. It installs for your Windows user only, so no administrator is
   needed: the program goes to `%LOCALAPPDATA%\Programs\Sharecrab`, a Start menu shortcut is made
   (a desktop one if you tick it), and it's listed in **Settings › Apps**.
   You choose whether it starts with Windows and whether the Print Screen key goes to Sharecrab
   instead of Windows' Snipping Tool.
   If your account is an administrator, Windows asks for permission once after the first start.
   This is for a small helper in `C:\Program Files\Sharecrab`, so that hotkeys also work when a
   program that runs as administrator is in front. It runs only then. Select No, and Sharecrab
   works without it.

The download is packed. It unpacks Sharecrab into your folder for temporary files, checks it, and
deletes it there when it has ended.

Running the setup again over an installed Sharecrab updates it; settings and pictures stay.

The download isn't code-signed, so Windows SmartScreen may say it doesn't recognise it the first
time: choose *More info › Run anyway*. To be sure the file is the one released, compare its SHA-256
fingerprint with the `.sha256` file beside it (and the release notes):

```
certutil -hashfile Sharecrab-Setup.exe SHA256
```

(or in PowerShell: `Get-FileHash Sharecrab-Setup.exe`). Sharecrab's own updater does this check by
itself and never starts a download whose fingerprint doesn't match.

### Linux

1. Open the [latest release](https://github.com/thomkr01/Sharecrab/releases/latest). Under **Assets**, download
   `sharecrab-<version>-linux-x86_64.tar.gz` and the `.sha256` file beside it.
2. Open a terminal in the folder with the two files, and run these commands:

   ```sh
   sha256sum -c sharecrab-*-linux-x86_64.tar.gz.sha256
   tar -xzf sharecrab-*-linux-x86_64.tar.gz
   ./sharecrab-*-linux-x86_64/install.sh
   ```

3. Start Sharecrab from the menu of your programs.

The first command must say **OK**. If it does not, delete the files and download them again.
Keep only one version in the folder, because each command must find one file.

The installer needs no password. It puts Sharecrab into your home folder, for you only: the program goes to
`~/.local/bin`. You can then delete the downloaded files.

Sharecrab needs a 64-bit PC (x86-64) and a system with glibc 2.35 or later, such as Ubuntu 22.04 or Debian 12.
It also needs the libraries of PipeWire and xkbcommon. If the installer names a missing library, install it.

On Ubuntu, Debian and Linux Mint:

```sh
sudo apt install libpipewire-0.3-0 libxkbcommon-x11-0
```

On Fedora:

```sh
sudo dnf install pipewire-libs libxkbcommon-x11
```

On Arch Linux:

```sh
sudo pacman -S --needed libpipewire libxkbcommon-x11
```

On openSUSE Tumbleweed:

```sh
sudo zypper install libpipewire-0_3-0 libxkbcommon-x11-0
```

Sharecrab finds new versions and installs them as you choose in **Settings**. It checks the SHA-256
fingerprint of each download first. You can also run `install.sh` of a new version over the old one. Settings and
pictures stay.

## Pictures and videos

Turn on **Use the built-in viewer** in setup or Settings. The installed copy opens
captures internally, registers Sharecrab Viewer in **Open with** and opens Windows
Default Apps. Choose the file types you want to open on double-click, including
.jpg, .jpeg and .png. Windows requires your confirmation for these choices.
On Linux, the switch adds the viewer to **Open with** in your file manager, and you choose there what opens a file.

Before registering, Sharecrab saves the previous app name for each extension when available.
Turn the switch off to remove Sharecrab Viewer’s registration. Settings and the interactive
uninstaller show the previous apps for types that still open in Sharecrab. If Sharecrab was
your default, select a replacement in Windows. You can also change defaults
from the uninstaller before removal. Sharecrab leaves Photos installed.
Portable copies use the switch only for files opened inside Sharecrab.
You can open a file directly with `Sharecrab.exe "C:\Pictures\example.jpg"`.

Use the arrows at the sides, or the Left and Right keys, to see the other pictures and
videos in the folder, sorted by name. Select **Edit photo** to open a still picture in the
image editor. **Open file location** shows the file in its folder. Pictures and videos are
always in the center and as large as the window allows. The buttons at the bottom change with
the type of file.

GIFs and videos play when you open them. One button plays and pauses. While a GIF or a video is
paused, a large play button shows in the center. For a video, the bar also shows the time and the length.

Keys in the viewer: F, F11 or a double-click switches full screen on and off, and Esc leaves it.
Space plays and pauses a GIF or a video. Ctrl+C copies the
picture at full size. Delete moves the file to the Recycle Bin after a question.

Select **Edit video** to change a video. Drag the ends of the time line to trim it. **Cut out
a part** marks a part in red, which is left out. **Crop** keeps the part of the picture that you
mark. **Sound on** switches the sound off in the new file. Save the result as a new MP4, or as a
GIF with 15 pictures a second and a width of 1280 at most. The original video does not change.

The GPUI viewer uses Rust decoders and needs no separate VLC or FFmpeg installation.

- Pictures include JPEG, PNG, APNG, GIF, WebP, BMP, TIFF, ICO, SVG, TGA, PNM, QOI,
  OpenEXR, HDR, DDS and farbfeld. SVG external files are disabled. Large images and
  animations have memory limits. GIFs stream through a bounded frame queue.
- iPhone photos (HEIC): on Windows, Sharecrab uses the decoder that Windows has. It needs **HEIF Image
  Extension** (free) and **HEVC Video Extensions** (about one dollar) from the Microsoft Store. Sharecrab
  tells you which one is missing. The converter saves these photos as PNG, JPEG, WebP, BMP or GIF.
  On Linux, Sharecrab cannot open these photos, because HEIC holds the patented format HEVC. A build with
  `--features heic` has a reader of its own, for Linux and for Windows without these parts. Check first if
  you need a licence.
- Video files: MP4, M4V, MOV, MKV, 3GP, WebM, WMV, AVI, MPG, MPEG and M2TS. Sharecrab decodes
  H.264 up to 1280 x 720 in MP4 and Matroska files. For larger H.264 and for other video, such as
  HEVC, VP9, AV1 and WMV, it uses the decoders that Windows has. Some of these are free extensions in the Microsoft Store.
  On Linux, Sharecrab decodes H.264, VP9 and AV1 itself. It cannot open other kinds of video there, such as HEVC.
  Protected content is unsupported. Seeking decodes from the key picture before the chosen time.

## Capturing

Open **Capture** in the menu, or use a hotkey. You can change each hotkey in **Settings › Hotkeys**.

![The Capture menu](docs/images/capture-menu.png)

Select 24, 30 or 60 FPS for videos in **Settings › Screen recording › Frame rate**. GIFs have their
own frame rate on the same page.

![The settings for screen recording, in the dark and the light theme](docs/images/recording-settings.png)

Scroll either way while dragging a region. Hold **Shift** while you scroll to capture a
wide page from side to side. The outline follows the captured part of
the page for as long as it shows on the screen. The bar reports the true pixel height. Backtracking
keeps the existing picture without adding duplicate rows. **Reverse** starts automatic
scrolling in the opposite direction.

With notifications enabled, stopping a recording shows **Click to open when ready**.
A click waits for successful encoding and metadata cleanup. The saved-file notification
still appears on completion.

### One window on GNOME

GNOME does not tell a program which windows are open. When you capture or record a window there, GNOME
shows its own list, and you choose the window. Sharecrab gets only that window, without what lies over it.

Turn on **Settings › Capture › Let Sharecrab see your windows** to skip that list. This adds a small
extension to GNOME, and you sign out and in again once. Then the active window, the list of windows, the window
inspector and fullscreen games work as on other desktops, and a click in the area picker takes a window.
The extension answers only Sharecrab and sends nothing anywhere. It goes when you turn it off or remove
Sharecrab. If Sharecrab came from a package of your distribution, turn it off before you remove the package.

### Replay

Replay keeps the last 15 seconds, 30 seconds or 1 minute of your main screen, with the sound that the
PC plays. It is off until you turn it on in **Settings › Screen recording › Replay**. Press
Ctrl+Shift+F10 to save the last seconds as an MP4. The voice from your microphone is included only when
**Also in replay** (on the Microphone card) is ticked.

While replay keeps the screen, the icon in the notification area shows a red dot. Replay stops for a screen
recording and starts again after it. Sharecrab keeps the video in memory and writes no file until you
save. But Windows can move memory to its page file, or to the disk when the PC hibernates. Sharecrab
never uploads a saved replay by itself.

On Linux with GNOME or KDE, the desktop asks you first if Sharecrab can see your screens. Share all of them.
The desktop shows a sign while replay is on. If you end the sharing there, replay goes off. Without hotkeys,
as on Sway, bind a key to `sharecrab --capture replay`.

Replay keeps nothing while the screen is locked. On Linux, it knows the locks of the desktops, and lockers
such as swaylock and i3lock. It does not stop for a locker that it does not know.

## Editing

Right-click a picture in the Gallery and select **Edit in image editor**. Draw on the picture, then
save it, copy it, upload it or pin it to the screen. **Save as new picture** keeps the original.

![The image editor with a box, an arrow, text and numbered steps](docs/images/editor.png)

## Themes

Select a theme in **Settings › Appearance**. A theme changes the colours of Sharecrab, its icons and
its logo. Dark or light is a separate choice.

![The themes on the Appearance page](docs/images/themes.png)

Click **Custom** to set each colour yourself. You can save your theme as a file and share it. The
[theme guide](docs/themes.md) tells how to make a theme.

## Uninstall

### Windows

**Settings › Apps › Sharecrab › Uninstall** (or run `Sharecrab.exe --uninstall`). When the
editor, the viewer or a recording is still open, **Close and remove** closes it and asks about pictures and videos
that aren't saved. The uninstaller puts back what Sharecrab changed in Windows:

- Sharecrab's startup entry removed or its saved previous value restored
- the helper for hotkeys and its scheduled task removed (Windows asks for permission)
- previous Print Screen setting restored if Sharecrab changed it
- Sharecrab Viewer registration and downloaded updates removed
- sign-ins Sharecrab kept in Credential Manager removed;
- its shortcuts and its Settings › Apps entry removed, and the program deleted.

Your pictures and recordings (in `Documents\Sharecrab`) are never deleted. The optional data checkbox removes settings, history, backups, thumbnails, application logs and the downloaded background removal model.

Command line: `Sharecrab-Setup.exe --install --quiet` installs with the default choices;
`Sharecrab.exe --uninstall --quiet` uninstalls without asking (keeping settings and history).

### Linux

Right-click the icon of Sharecrab in the menu of your programs and choose **Uninstall Sharecrab**, or run
`~/.local/bin/sharecrab --uninstall`. Sharecrab asks first. Add `--yes` to uninstall without a question. Your
pictures and recordings are never deleted. Settings and history stay too, unless you tick the box.

## Build

Download the source ZIP from the release or check out the matching tag.

### Windows

Install stable Rust for Windows x64 MSVC, Visual Studio C++ Build Tools with
Desktop development with C++, and the Windows SDK including fxc.exe and mt.exe.
From the extracted folder in PowerShell, run the following commands.
Set SHARECRAB_VERSION to the version that you downloaded.

```powershell
$env:SHARECRAB_VERSION = '0.3.4'
$env:SHARECRAB_REPO = 'thomkr01/Sharecrab'
$env:GPUI_FXC_PATH = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
cargo build --release --locked --target x86_64-pc-windows-msvc --bin sharecrab
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
$env:SHARECRAB_PROGRAM = (Resolve-Path target\x86_64-pc-windows-msvc\release\sharecrab.exe).Path
cargo build --release --locked --target x86_64-pc-windows-msvc -p sharecrab-setup
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
Copy-Item target\x86_64-pc-windows-msvc\release\sharecrab-setup.exe Sharecrab-Setup.exe
(Get-FileHash Sharecrab-Setup.exe -Algorithm SHA256).Hash | Set-Content Sharecrab-Setup.exe.sha256 -Encoding ASCII
```

The first build downloads dependencies. Keep the target folder for faster rebuilds.
No GitHub sign-in is needed. The second build packs `sharecrab.exe` into the setup. Sharecrab
offers to install when its filename contains "setup" or it is launched with `--install`. For
development, leave SHARECRAB_VERSION unset and Cargo uses 0.1.0. The manifest is generated by build.rs.

### Linux

Install stable Rust. On Ubuntu 24.04 or later, install the other parts and build with these commands:

```sh
sudo apt install build-essential clang cmake pkg-config git libpipewire-0.3-dev libxkbcommon-x11-dev libfreetype-dev libfontconfig-dev
export SHARECRAB_VERSION=0.5.0 SHARECRAB_REPO=thomkr01/Sharecrab
cargo build --release --locked --bin sharecrab
```

The program is `target/release/sharecrab`.

This build has an encoder for H.264. Add `--no-default-features` to leave it out of the
program. Sharecrab then records and saves WebM files with VP9 and Opus.

### Optional playback tests

The regular build does not need test media or FFmpeg. To run the additional
playback tests, create `tests/media` and run these commands inside that directory.

The two fixtures contain the same one-second synthetic test pattern and 440 Hz tone.
The video has 24 frames including B-frames. They can be regenerated with the following commands.

```sh
ffmpeg -f lavfi -i testsrc2=size=160x96:rate=24 -f lavfi -i sine=frequency=440:sample_rate=48000 -t 1 -c:v libx264 -bf 2 -c:a aac b-frames.mp4
ffmpeg -i b-frames.mp4 -c copy b-frames.mkv
```

From the project root run `cargo test --bin sharecrab -- playback::tests --ignored`.

## Privacy

Sharecrab sends nothing about you. It asks GitHub's public release list for a newer
version once a day and keeps a local log in
`Documents\Sharecrab\Logs`, on Linux in `~/.local/share/sharecrab/Logs`. Uploads go only where you choose.
If you switch on the unofficial Imgur option and Imgur refuses an upload, that file goes to Catbox.

## Licence

Sharecrab is free software under the GNU General Public License, version 3
([LICENSE](LICENSE)): anyone may use, change and share it, and shared
changes stay open too. It's built with open-source Rust libraries.
[CREDITS.md](CREDITS.md) lists each one with its licence.

The photos in the screenshots are from NASA ([images.nasa.gov](https://images.nasa.gov)). NASA does not
endorse Sharecrab.
