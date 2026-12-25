# Build Sharecrab

Download the source ZIP of a release, or check out its tag.

## Windows

Install these programs first:

- stable Rust for Windows x64 MSVC
- Visual Studio C++ Build Tools with **Desktop development with C++**
- the Windows SDK with `fxc.exe` and `mt.exe`.

Open PowerShell in the source folder and run these commands. Set `SHARECRAB_VERSION` to the version that you downloaded.

```powershell
$env:SHARECRAB_VERSION = '0.5.0'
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

The first command that builds downloads the libraries. You need no GitHub sign-in. Keep the `target` folder, because the
next build is then faster. The second build packs `sharecrab.exe` into the setup.

For development, do not set `SHARECRAB_VERSION`. The version is then 0.1.0.

## Linux

Install stable Rust. On Ubuntu 24.04 or later, install the other parts and build with these commands:

```sh
sudo apt install build-essential clang cmake pkg-config git libpipewire-0.3-dev libxkbcommon-x11-dev libfreetype-dev libfontconfig-dev
export SHARECRAB_VERSION=0.5.0 SHARECRAB_REPO=thomkr01/Sharecrab
cargo build --release --locked --bin sharecrab
```

The program is `target/release/sharecrab`.

This build has an encoder for H.264. Add `--no-default-features` to leave it out of the
program. Sharecrab then records and saves WebM files with VP9 and Opus.

## Read iPhone photos

Add `--features heic` to the build. Sharecrab then reads HEIC photos itself, on Linux and on a Windows PC without the
parts from the Microsoft Store. Check first if you need a licence, because HEIC uses the patented format HEVC.

## Playback tests

The build needs no test videos and no FFmpeg. Some playback tests need them, and they run only when you ask for them.
Make the folder `tests/media` and run these commands in it. They make two videos of one second with a test picture and
a tone.

```sh
ffmpeg -f lavfi -i testsrc2=size=160x96:rate=24 -f lavfi -i sine=frequency=440:sample_rate=48000 -t 1 -c:v libx264 -bf 2 -c:a aac b-frames.mp4
ffmpeg -i b-frames.mp4 -c copy b-frames.mkv
```

Then run `cargo test --bin sharecrab -- playback::tests --ignored` in the source folder.
