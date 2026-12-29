# Build Sharecrab

Sharecrab builds on an empty computer from this repository. The first build downloads the libraries
that `Cargo.lock` names. You do not need a GitHub account. Keep the build folders for faster builds.

The Rust version is in `rust-toolchain.toml`. `rustup` installs it by itself. To change the version,
change it in that file, then build and test on both systems. Make the change its own commit.

## Windows

Install these:

- Git
- [rustup](https://rustup.rs), for the x64 MSVC host
- Visual Studio C++ Build Tools with "Desktop development with C++"
- the Windows SDK, with `fxc.exe` and `mt.exe`

Run all commands in PowerShell, in the folder of the code.

```powershell
$env:GPUI_FXC_PATH = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
```

A test build is named DevSharecrab and runs beside an installed Sharecrab:

```powershell
cargo build --locked
```

Tests. Some of them use the real screen, the mouse and the clipboard:

```powershell
cargo test --locked
```

The setup of a release. Set `SHARECRAB_VERSION` to the version that you build. The second build packs
`sharecrab.exe` into the setup. Put the release notes in `dist\notes.md` first.

```powershell
$env:SHARECRAB_VERSION = '0.5.0'
$env:SHARECRAB_NOTES = Get-Content dist\notes.md -Raw -Encoding utf8
$env:SHARECRAB_REPO = 'thomkr01/Sharecrab'
cargo build --release --locked --target x86_64-pc-windows-msvc --bin sharecrab
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
$env:SHARECRAB_PROGRAM = (Resolve-Path target\x86_64-pc-windows-msvc\release\sharecrab.exe).Path
cargo build --release --locked --target x86_64-pc-windows-msvc -p sharecrab-setup
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
Copy-Item target\x86_64-pc-windows-msvc\release\sharecrab-setup.exe Sharecrab-Setup.exe
(Get-FileHash Sharecrab-Setup.exe -Algorithm SHA256).Hash | Set-Content Sharecrab-Setup.exe.sha256 -Encoding ASCII
```

Sharecrab offers to install when its file name contains "setup" or you start it with `--install`.

## Linux

Use an x86-64 computer. Install Git and Docker. You must be able to run `docker` without `sudo`. Docker does the rest: the
scripts in `tools/linux` make an image with Ubuntu 22.04, the pinned Rust and the other packages.
The program that comes out starts on Ubuntu 22.04, Debian 12 and newer systems.

A test build. The program is `target/linux/debug/sharecrab`.

```sh
bash tools/linux/cargo.sh build --locked
```

All tests, with and without the H.264 encoder. A warning is a failure.

```sh
bash tools/linux/test.sh
```

GitHub runs the tests on Windows and Linux for each push. `.github/tests/left-out.txt` names each
test that it leaves out, with the reason.

The package of a release. The folder must be at the commit that you publish, with no changes.
`dist/notes.md` is the file with the release notes, the same file that the Windows setup gets. Git
ignores the `dist` folder. A new file in another place is a change.

```sh
bash tools/linux/make.sh 0.5.0 "$(git rev-parse HEAD)" dist/notes.md dist
```

The result is `dist/sharecrab-0.5.0-linux-x86_64.tar.gz` and its `.sha256` file. `make.sh` checks
both. To check them again, for example after a download, run this. The commit must be the full id.

```sh
bash tools/linux/check.sh dist/sharecrab-0.5.0-linux-x86_64.tar.gz 0.5.0 <commit> dist/notes.md
```

A release needs both files. The updater ignores a package that has no correct `.sha256` file.

The build results are in `target/linux`. The libraries are in `~/.cache/sharecrab-build`. To keep them
in another folder, set `SHARECRAB_CACHE`.
Behind a proxy, give Docker its settings in `SHARECRAB_BUILD_FLAGS` (for the image) and
`SHARECRAB_FETCH_FLAGS` (for the download of the libraries).

### Without H.264

A build for Linux has an encoder for H.264. Add `--no-default-features` to leave it out of the
program. Sharecrab then records and saves WebM files with VP9 and Opus. It still
plays H.264. That format is patented, so check if you need a licence before you share a build.

### Read iPhone photos

Add `--features heic` to the build. Sharecrab then reads HEIC photos itself, on Linux and on a Windows
PC without the parts from the Microsoft Store. Check first if you need a licence, because HEIC uses the
patented format HEVC.

## Optional playback tests

These need FFmpeg, only to make two test files. Make the folder `tests/media` and run these commands
in it. Each file has the same test picture and tone of one second, 24 pictures with B-frames.

```sh
ffmpeg -f lavfi -i testsrc2=size=160x96:rate=24 -f lavfi -i sine=frequency=440:sample_rate=48000 -t 1 -c:v libx264 -bf 2 -c:a aac b-frames.mp4
ffmpeg -i b-frames.mp4 -c copy b-frames.mkv
```

Then run this from the folder of the code. On Linux, start it with `bash tools/linux/cargo.sh` in the
place of `cargo`.

```sh
cargo test --bin sharecrab -- playback::tests --ignored
```

Delete `tests/media` before you make a release.

## Names that old copies count on

Installed copies of Sharecrab use these names to update themselves and to read their data. You can
add names. Do not rename or remove one, and do not give one another meaning.

- Release files: `Sharecrab-Setup.exe`, `sharecrab-<version>-linux-x86_64.tar.gz` and the `.sha256`
  file of each. A package for ARM ends in `-linux-aarch64.tar.gz`. Versions after 0.5.0 also take
  a package that ends in `.tar.xz`, and prefer it.
- Arguments: `--update`, `--prepare`, `--tray`, `--minimized`, `--after-update` and `--version`.
- Names by which two running copies find each other (`src/updates.rs`): `SharecrabUp`,
  `SharecrabAnswers`, `SharecrabFinishing` and `SharecrabUpdate`.
- The repository for updates: `thomkr01/Sharecrab`.
- Folders on Windows: `Documents\Sharecrab`, `%LOCALAPPDATA%\Sharecrab` and
  `%LOCALAPPDATA%\Programs\Sharecrab`.
- Folders on Linux: `sharecrab` in the XDG folders for data, settings, cache and state,
  `Pictures/Sharecrab` and `~/.local/bin/sharecrab`.
- Files: `settings.json` and `history.jsonl`.
