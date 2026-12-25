<h1 align="center"><img src="docs/images/banner.svg" alt="Sharecrab: capture, edit and share your screen" width="100%"></h1>

<p align="center">
  Take a screenshot, record your screen, edit the result and share it.<br>
  Sharecrab is one free program for Windows and Linux.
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
  <a href="#capture">Capture</a> · <a href="#edit">Edit</a> · <a href="#record">Record</a> · <a href="#share-and-find">Share</a> · <a href="#themes-glass-and-gradients">Themes</a> · <a href="#install">Install</a> · <a href="#privacy">Privacy</a>
</p>

<p align="center">
  <img src="docs/images/looks.webp" alt="The Gallery in four looks, side by side: gradient icons in Sunset, light in Coral, dark in Peacock, and Clear water glass" width="100%">
</p>

<p align="center"><em>One Gallery in four looks: icons with gradients, a light theme, a dark theme and Clear water glass.</em></p>

## New in 0.5.0

- **Sharecrab runs on Linux.** It has captures, recordings, replay, editors, the Gallery, uploads and
  updates there, too.
- **Clear water** is a new glass for the window. You set it from clear to tinted.
- **An unsaved video edit comes back** after a forced shutdown.
- **iPhone photos (HEIC) open on Windows.** They need two parts from the Microsoft Store.
- **Updates install faster**, and they wait until you finish your work. If the new version does not start, the old one
  comes back.

The [release page](https://github.com/thomkr01/Sharecrab/releases/latest) has the full list.

## Capture

Press a key, or open **Capture** in the menu.

![The Capture menu over the Gallery, on Clear water glass](docs/images/capture-menu.webp)

- Capture the full screen, a window, a monitor or a region.
- Capture a long page. Sharecrab scrolls it for you, or you scroll it yourself.
- Copy the text from a picture or from the screen. Sharecrab reads it on your PC.
- Read a QR code, pick a colour, or measure with the ruler.
- Pin a picture to the screen, so that it stays on top.

These are the first hotkeys. You can change them in **Settings › Hotkeys**.

| Keys | What they do |
| --- | --- |
| Print Screen | Capture the full screen |
| Ctrl + Print Screen | Capture a region |
| Alt + Print Screen | Capture the active window |
| Ctrl + Alt + Print Screen | Copy text from the screen |
| Shift + Print Screen | Record a video |
| Ctrl + Shift + Print Screen | Record a GIF |

Some Linux desktops keep Print Screen for themselves. [Capture and record](docs/capture.md) tells which keys you use there.

## Edit

Right-click a picture in the Gallery and select **Edit in image editor**. Draw arrows, boxes, text and numbered steps.
Crop the picture. Blur, pixelate or black out what others must not see. Then save the picture, copy it, upload it or pin
it to the screen. **Save as new picture** keeps the original.

![The image editor with a box, an arrow, text and numbered steps](docs/images/editor.webp)

**Tools** can also convert, resize, combine and compare pictures, add a watermark, and remove a background or personal
details.

## Record

Record the screen, a region or a window as a video or a GIF. Add your webcam. A video can also have the
sound of the PC and your microphone.

**Replay** keeps the last 15 seconds, 30 seconds or 1 minute of your main screen. Something good happened? Press
Ctrl + Shift + F10 to save it. Replay is off until you turn it on.

Then cut the video in Sharecrab. Split it, delete the parts that you do not want, crop it and set the volume. Your
original video does not change.

![The video editor with a video in three parts and its sound](docs/images/video-editor.webp)

## Share and find

- **Upload** to Catbox, Litterbox, Imgur, Uguu, vgy.me, Dropbox, OneDrive, Google Drive or your own server.
  Sharecrab copies the link for you. It uploads nothing until you choose it.
- **Find it again** in the Gallery and the History. The search also finds the text inside your pictures.
- **Bring your ShareX setup** with you: settings, hotkeys, destinations and history.

## Themes, glass and gradients

Choose one of 21 themes in **Settings › Appearance**. Each has a dark and a light look, and its own logo.

![All 21 themes on the Appearance page, in four looks side by side](docs/images/themes.webp)

- **Glass** lets the desktop show through the window. Choose one of seven glasses, or set each value yourself.
- **Gradients** give the icons the colours of the logo.
- **Colour-blind friendly** makes the colours easy to tell apart without red and green.
- **Your own theme** has the colours and the logo that you choose. Save it as a file and share it. The
  [theme guide](docs/themes.md) tells how.

## Install

### Windows

1. Download [Sharecrab-Setup.exe](https://github.com/thomkr01/Sharecrab/releases/latest/download/Sharecrab-Setup.exe).
2. Open it and select **Install**. You need no administrator rights.

The download has no code signature, so Windows can say that it does not know the program. Select
**More info › Run anyway**. You can [check the file](docs/install.md#check-the-download) first.

### Linux

1. Open the [latest release](https://github.com/thomkr01/Sharecrab/releases/latest). Under **Assets**, download
   `sharecrab-<version>-linux-x86_64.tar.gz` and the `.sha256` file beside it.
2. Open a terminal in the folder with the two files, and run these commands:

   ```sh
   sha256sum -c sharecrab-*-linux-x86_64.tar.gz.sha256
   tar -xzf sharecrab-*-linux-x86_64.tar.gz
   ./sharecrab-*-linux-x86_64/install.sh
   ```

   The first command must say **OK**.
3. Start Sharecrab from the menu of your programs.

You need no password. Sharecrab runs on 64-bit PCs with Ubuntu 22.04, Debian 12, Linux Mint 22, Fedora, Arch Linux
and newer systems. If the installer names a missing library, see [the libraries for your system](docs/install.md#libraries-on-linux).
Each desktop lets programs do different things. [Sharecrab on Linux desktops](docs/capture.md#linux-desktops) tells what
to expect.

Sharecrab finds new versions by itself. Your settings and pictures stay when you update.
[Install, update and uninstall](docs/install.md) has the details.

## Privacy

Sharecrab sends nothing about you. Your pictures, the history and the log stay on your PC. Uploads go only where you
choose, with [one exception for Imgur](docs/install.md#what-sharecrab-sends). Sharecrab asks GitHub for a new version when
it starts and every hour. In **Settings › About**, you choose what it does then.
[More about privacy](docs/install.md#what-sharecrab-sends).

## More

- [Install, update and uninstall](docs/install.md)
- [Capture and record: scrolling, replay, windows on GNOME, Linux desktops](docs/capture.md)
- [The viewer, the video editor and the file types](docs/viewer.md)
- [Make a theme or a glass](docs/themes.md)
- [Build Sharecrab yourself](docs/build.md)

## Licence

Sharecrab is free software under the GNU General Public License, version 3 ([LICENSE](LICENSE)). You can use it, change
it and share it. Changes that you share stay open, too. Sharecrab uses open-source Rust libraries, and
[CREDITS.md](CREDITS.md) lists them with their licences.

The photos in the pictures are from NASA ([images.nasa.gov](https://images.nasa.gov)). NASA does not endorse
Sharecrab.
