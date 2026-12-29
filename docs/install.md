# Install, update and uninstall

The [first steps](../README.md#install) are in the README. This page has the details.

## Windows

The setup installs Sharecrab for your Windows account only. The program goes to
`%LOCALAPPDATA%\Programs\Sharecrab`. The setup adds a shortcut to the Start menu. You choose these things:

- whether Sharecrab starts with Windows
- whether the Print Screen key goes to Sharecrab instead of the Snipping Tool of Windows
- whether you get a shortcut on the desktop
- whether updates install silently
- whether images and videos open in Sharecrab.

If your account is an administrator, Windows asks for permission once after the first start. This is for a small helper
in `C:\Program Files\Sharecrab`. With the helper, hotkeys also work when a program that runs as administrator is in
front. The helper runs only then. Sharecrab works without it, so you can select **No**.

The setup unpacks Sharecrab into your folder for temporary files and checks it there. It deletes this copy when it ends.

### Check the download

Each release has a SHA-256 fingerprint of the setup, in the release notes and in the `.sha256` file. Compare it with
the fingerprint of your file:

```
certutil -hashfile Sharecrab-Setup.exe SHA256
```

In PowerShell, use `Get-FileHash Sharecrab-Setup.exe`.

### Install without questions

`Sharecrab-Setup.exe --install --quiet` installs Sharecrab with the usual choices. An installed copy keeps its
choices.

## Linux

The installer puts Sharecrab into your home folder, for you only. The program goes to `~/.local/bin`. You can then
delete the downloaded files.

If `sha256sum` does not say **OK**, delete the files and download them again. Keep only one version in the folder,
because each command must find one file.

### Libraries on Linux

Sharecrab needs a 64-bit PC (x86-64) and a system with glibc 2.35 or later. It also needs the libraries of PipeWire and
xkbcommon. If the installer names a missing library, install it.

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

## Updates

Sharecrab looks for a new version on GitHub when it starts and every hour. It checks the SHA-256 fingerprint of each download, and it never
starts a file with a wrong one. **Settings › About › When an update is found** has four choices:

- **Tray dot only**
- **Notify**
- **Download and notify**
- **Install silently** (the usual choice).

An update waits until you finish your work in Sharecrab. If the new version does not start, the old one comes back.

You can also run the setup, or `install.sh`, of any version over your installed Sharecrab. This repairs a damaged copy.
Your settings and pictures stay.

## If something goes wrong

When one task fails, usually only that task stops. In rare cases Sharecrab starts again. A window says what failed and what you can do, with a short code such as
`SAVE-02`. You can copy the code and open the log. Nothing is sent anywhere.

## Uninstall on Windows

Open **Settings › Apps** in Windows, select **Sharecrab** and select **Uninstall**. If the editor, the viewer or a
recording is open, **Close and remove** closes it. It asks first about pictures and videos that you did not save.

The uninstaller removes the program with its licence texts, and takes back what Sharecrab changed in Windows:

- the start with Windows
- the helper for hotkeys (Windows asks for permission)
- the Print Screen setting, if Sharecrab changed it
- the entries of Sharecrab Viewer, and downloaded updates
- the sign-ins that Sharecrab kept in Credential Manager
- the shortcuts and the entry in **Settings › Apps**.

The uninstaller never deletes your pictures and recordings in `Documents\Sharecrab`. Select the box for your data to
remove these things, too:

- settings, history and backups
- the small pictures of the Gallery
- the log
- the downloaded model for background removal.

`Sharecrab.exe --uninstall --quiet` uninstalls without a question. It keeps the settings and the history.

## Uninstall on Linux

Right-click the icon of Sharecrab in the menu of your programs and select **Uninstall Sharecrab**. You can also run
`~/.local/bin/sharecrab --uninstall`. Sharecrab asks first. Add `--yes` to uninstall without a question.

The uninstaller never deletes your pictures and recordings. Settings and history stay too, unless you tick the box for them.

## What Sharecrab sends

Sharecrab sends nothing about you. It uses the internet only for these things:

- It asks the public release list on GitHub for a new version, and it downloads updates.
- It uploads a file when you choose that, or when you turn on an upload after each capture. The file goes to the
  service that you chose.
- If you turn on the unofficial Imgur option and Imgur refuses a file, the file goes to Catbox.
- It sends a picture to an AI service only when you set up **AI analysis** and use it.
- Some tools need the internet for their work. Examples are the link shortener and the download of the model for
  background removal.

Sharecrab reads the text in your pictures on your PC. The log also stays on your PC. It is in `Documents\Sharecrab\Logs`
on Windows, and in `~/.local/share/sharecrab/Logs` on Linux.
