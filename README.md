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
  <a href="#capture">Capture</a> · <a href="#copy-text-from-the-screen">Text</a> · <a href="#edit">Edit</a> · <a href="#record">Record</a> · <a href="#share">Share</a> · <a href="#find-it-again">Search</a> · <a href="#tools">Tools</a> · <a href="#themes">Themes</a> · <a href="#install">Install</a>
</p>

![The Gallery of Sharecrab on Clear water glass, over a photo of the Earth](docs/images/hero.webp)

## Capture

Press **Ctrl + Print Screen** and drag over the part that you want. The magnifier shows each pixel, so you hit the edge
exactly. You can also click a window, or capture the full screen or one monitor.

![A region is selected on a web page, with its size and the magnifier](docs/images/region.webp)

### Long pages

Turn the wheel while you drag, and the capture grows with the page. You get one long picture. Sharecrab can also
scroll for you.

![A scrolling capture of a web page. The bar shows its height: 2791 pixels](docs/images/scrolling.webp)

### Your first hotkeys

You can change them in **Settings › Hotkeys**.

| Keys | What they do |
| --- | --- |
| Print Screen | Capture the full screen |
| Ctrl + Print Screen | Capture a region |
| Alt + Print Screen | Capture the active window |
| Ctrl + Alt + Print Screen | Copy text from the screen |
| Shift + Print Screen | Record a video |
| Ctrl + Shift + Print Screen | Record a GIF |

Some Linux desktops keep Print Screen for themselves. [Capture and record](docs/capture.md) tells which keys you use there.

## Copy text from the screen

Press **Ctrl + Alt + Print Screen** and drag over the text. It can be in a picture, a video or a program that does not
let you copy. Sharecrab reads it on your PC, and you copy it with one click.

![Text from a web page, read by Sharecrab and ready to copy](docs/images/text-reading.webp)

## Edit

Draw arrows, boxes, text and numbered steps. Blur, pixelate or black out what others must not see. Then save the
picture, copy it, upload it or pin it to the screen. For small details, zoom in with **Ctrl** and the mouse wheel,
and move the picture with the wheel. A text can have a **Background**, light or dark by itself, so that you can read
it on each picture. **Save** makes a new picture and keeps the original.
If you hide something in a picture, the original still shows it. Delete the original if you do not need it.

![The image editor with a box, an arrow, text and numbered steps](docs/images/editor.webp)

## Record

Record the screen, a region or a window as a video or a GIF. A small bar shows the time and has the buttons to pause and
stop. Add your webcam. A video can also have the sound of the PC and your microphone.

![A web page is recorded. The recording bar below it shows the time and the buttons](docs/images/recording.webp)

### Replay

Something good happened, and you did not record it? Turn on **Replay**. It keeps the last 15 seconds, 30 seconds or
1 minute of your main screen or of all your screens, with the sound of the PC. Press **Ctrl + Shift + F10** to save them
as a video, or as one video for each screen. Replay is off until you turn it on.

![The Screen recording settings: Replay is on and keeps 30 seconds](docs/images/replay.webp)

### Cut your video

Split the video, delete the parts that you do not want, crop it and set the volume. Your original video does not change.

![The video editor with a video in three parts and its sound](docs/images/video-editor.webp)

## Share

Upload to Catbox, Litterbox, Imgur, Uguu, vgy.me, Dropbox, OneDrive, Google Drive or your own server. Sharecrab copies
the link for you. It uploads nothing until you choose it.

![The list of places to upload to, in the Destinations settings](docs/images/sharing.webp)

## Find it again

To select several captures, hold **Ctrl** or **Shift** and click, press **Ctrl+A**, or draw a frame around them with the
mouse. You can then copy, upload, remove or delete them together. If you remove captures from the history by mistake,
select **Undo** or press **Ctrl+Z**.

The Gallery and the History keep all your captures. The search looks at names and dates, and also at the text inside your
pictures.

![A search for the word coast finds four screenshots by the text in them, and one photo by its name](docs/images/search.webp)

## Tools

Pick a colour from the screen, measure with the ruler, read or make a QR code, or pin a picture so that it stays on top.
**Image and file tools** can also convert, resize, combine and compare pictures, add a watermark, make a GIF from a
video, and remove a background or personal details.

![The Tools menu over the Gallery](docs/images/tools.webp)

## Themes

Choose one of 21 themes in **Settings › Appearance**. Each has a dark and a light look, and its own logo.

![One Gallery in four looks, with their names above them: Gradients, Light, Dark and Glass](docs/images/themes.webp)

- **Gradients** give the icons the colours of the logo.
- **Light** and **Dark** are there for each theme.
- **Glass** lets the desktop show through the window. Choose a glass, such as Clear water, or set each value yourself.
  Your system decides which glasses you can use. [Make a glass](docs/themes.md#make-a-glass) tells more.
- **Colour-blind friendly** makes the colours easy to tell apart without red and green.
- **Your own theme** has the colours and the logo that you choose. Save it as a file and share it. The
  [theme guide](docs/themes.md) tells how.

## New in 0.5.0

- **Sharecrab runs on Linux.** It has captures, recordings, replay, editors, the Gallery, uploads and updates there, too.
- **Clear water** is a new glass for the window. You set it from clear to tinted.
- **An unsaved video edit comes back** after a forced shutdown.
- **iPhone photos (HEIC) open on Windows.** They need two parts from the Microsoft Store.
- **Updates install faster**, and they wait until you finish your work. If the new version does not start, the old one
  comes back.

The [release page](https://github.com/thomkr01/Sharecrab/releases/latest) has the full list.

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

Do you use ShareX now? Sharecrab can take over its settings, hotkeys, destinations and history.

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
- [Build Sharecrab yourself](docs/building.md)
- [Add, change or remove a part of the program](docs/changing-the-code.md)

## Licence

Sharecrab is free software under the GNU General Public License, version 3 ([LICENSE](LICENSE)). You can use it, change
it and share it. Changes that you share stay open, too. Sharecrab uses open-source Rust libraries, and
[CREDITS.md](CREDITS.md) lists them with their licences.

The licence gives no right to use the name, the logo and the icon of Sharecrab for another program or a changed copy.
[TRADEMARKS.md](TRADEMARKS.md) has the exact terms.

The photos in the pictures are from NASA ([images.nasa.gov](https://images.nasa.gov)). NASA does not endorse
Sharecrab.
