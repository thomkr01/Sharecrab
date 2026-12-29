# Libraries

This page says how Sharecrab watches its libraries and how it keeps the ones that are changed.
[CREDITS.md](../CREDITS.md) names each library and its licence. The build stops if that list is wrong.

## The check

`deny.toml` holds the rules. Install the tool once, then run the check from the repository's folder:

```
cargo install cargo-deny --version 0.22.3 --locked
cargo deny --locked --workspace check
```

It checks the libraries of the Windows and the Linux release, with the default features.

| Part | It fails when |
|---|---|
| advisories | A library has a security notice, has no maintainer any more, or its version was withdrawn |
| licenses | A library has a licence that the list does not allow |
| sources | A library comes from an address that the list does not name |
| bans | A library is in the program in a second version that `deny.toml` does not name |

Run it for each change and also once a day. The check reads the newest security notices each
time. So it can fail although nothing in the repository changed.

When it fails:

1. Read how the fault can reach Sharecrab: which data goes into that library.
2. Raise the version. A new version of a library also changes `Cargo.lock` and `CREDITS.md`.
3. If that is not possible, add an exception to `deny.toml` by name, with the reason.
   Never turn off a whole part of the check.

An exception that is not needed any more gives a warning. Remove it.

## What the check cannot see

- A fault in code that has no security notice.
- A fault in the changed code of our forks. Also do not expect it to report a notice about the
  original of a fork. Read the notices of the original when you look for new versions there.
- C code that a library carries inside it.
- Which licences the code inside a library has, when the library names only one.

## Our forks

A fork is a copy of a library that we changed. Each one is pinned to an exact commit in
`Cargo.toml`. The rules for all of them:

- Keep each commit that a release uses on a branch that is never deleted or rewritten.
- Put changes on top. Do not rewrite a branch that a release uses.
- Keep the licence and the copyright lines of the original.

| Fork | Release | Commit | Branch |
|---|---|---|---|
| [gpui](https://github.com/thomkr01/gpui) | 0.3.1 to 0.4.7 | `cde15d2b` | `windows-idle` |
| | 0.4.8 | `5c9e98085c` | `video-surfaces` |
| | 0.5.0 | `8151d59891` | `linux-windows` |
| | after 0.5.0 | `fde7015df5` | `linux-windows` |
| [zbus](https://github.com/thomkr01/zbus) | after 0.5.0 | `73d6ac56` | `5.19-unknown-header` |
| [rusty_h264](https://github.com/thomkr01/rusty_h264) | 0.4.8 and 0.5.0 | `1a31e1b4` | `main` |
| [rusty_vp9](https://github.com/thomkr01/rusty_vp9) | 0.4.8 | `b35dc8b3` | `main` |
| | 0.5.0 | `07d804e6` | `main` |
| [nanocodec-analysis](https://github.com/thomkr01/rusty_vp9/tree/scroll-hint) | after 0.5.0 | `72d85e17` | `scroll-hint` of rusty_vp9 |

### GPUI (the user interface)

- Original: [zed-industries/gpui](https://github.com/zed-industries/gpui), Apache-2.0.
- It stands on commit `3a887c8b` of 22 December 2026, which is newer than version 0.3.0.

Changes for Windows:

| Change | Why |
|---|---|
| Keep a forced render that arrives during an app update | Text and pictures could be missing in a window that opens |
| Release the graphics device while no window is shown | The app waits in the tray. A graphics driver can wake up all the time there |
| Draw video surfaces | A video picture stays on the graphics card instead of a copy each time |
| Put the window's picture on the upper layer | Sharecrab draws its own layer behind a window, for glass |
| Keep clicks and keys that come while the app is busy | They were lost |
| Scroll one window height for a wheel notch of one screen | One notch went to the end of the list |
| Draw one frame for each refresh of the screen | Some frames were never shown, so scrolling was less smooth |

Changes for Windows and Linux:

| Change | Why |
|---|---|
| Glide over the distance of a mouse wheel notch | A jump is hard to follow with the eyes |
| Let an image let go of its pixels once it is uploaded | The gallery kept each picture two times |
| Draw an animated picture only when its next one is due | The window drew at each refresh of the screen |
| Keep the speed of an animation with short pictures | It played too slowly |

Changes for Linux:

| Change | Why |
|---|---|
| Open a fullscreen window on the chosen display | The area picker covers each display with one window |
| Release the graphics device while no window is open | Less memory in the tray |
| Accept a Wayland keyboard without a keymap | The app stopped with a panic |
| Share the pipelines between windows | A second window opens sooner and uses less memory |
| Offer a dragged file for copying only | A drag must not move the file |
| Move layer surfaces when they are dragged | These windows did not move |
| Close a tooltip when the pointer leaves the window | It stayed on the screen |
| Open PopUp windows above Wayland through the X server | GNOME has no layer for windows that stay on top |
| Find the scale of windows above Wayland without `Xft.dpi` | A window could show at half its size |
| Give the current size of an X11 display | The size was old after a monitor changed |
| Let an app draw beneath the content of a window | For glass |
| Show a picture at the pointer while files are dragged | The drag showed only the pointer |
| End the move of a layer when the pointer leaves it | A window followed the pointer again |
| Keep running when the X server above Wayland ends | The whole app ended |
| Let an app draw over the content of a window | For the shutter animation |
| Follow a changed scale above Wayland | Windows kept the old scale |
| Show a number at the start of right-to-left text | The number was missing |
| Tell a held key from a new press on X11 | A key that stayed down counted as pressed again and again |
| Tell the X11 window manager where a window opens | It could put the window in another place |
| Zoom with a pinch as far as the fingers go | The zoom did not follow the fingers |

To take a newer GPUI:

1. Make a new branch on a fixed commit of the original.
2. Apply our changes with `git cherry-pick`, in their order. Drop each one that the original has now.
3. Build Sharecrab with the new folder. Do the tests below.
4. Push the branch. Then set the commit in `Cargo.toml`, `Cargo.lock` and this page.

Tests after a move: all tests of Sharecrab on Linux and on Windows, the screen tests on Windows,
the app on X11, Sway and GNOME, the memory while the app waits in the tray, video playback, the
glass, and the tooltips and drags.

### zbus 5 (talks to the desktop, Linux)

- Original: the part `zbus` of [zbus](https://github.com/z-galaxy/zbus) 5.19.0, MIT.
- The first commit of the branch is the package from crates.io without a change.

| Change | Why |
|---|---|
| Ignore header fields and flags that zbus does not know | Any peer on the bus could cut the connection (RUSTSEC-2026-0724) |

Drop the fork when no part of the program needs zbus 5 any more: `cargo tree -i zbus@5.19.0` names them. The library
check does not report notices for a library from Git, so read the notices of zbus when you change libraries.

Tests after a change: `cargo test --features p2p --test unknown_header` in the fork.

### rusty_h264 (reads H.264 video)

- Original: [remade-with-rust/rusty_h264](https://github.com/remade-with-rust/rusty_h264), BSD-2-Clause.
- It stands on commit `5e091af5`, version 0.19.0. The original has newer versions.

| Change | Why |
|---|---|
| `StreamDecoder`: several threads while the stream arrives | Large videos played too slowly |
| `StreamInfo`: size, colours and order from the header | The player needs them before the first picture |
| Damaged streams do not cause a panic (three changes) | A damaged file stopped the app |
| `pending()`: how many pictures are still to come | A lost picture gave all later ones the wrong time |

To take a newer version: the fork does not share its history with the original, so a merge does
not work. Make a new branch whose first commit is the source of the new version, without the parts
that the fork leaves out. Then apply our commits with `git cherry-pick`. The commits for the
threads are the part that conflicts most. Then run `cargo test --release` in the fork, which
compares the pictures with those of the plain decoder, and play videos in Sharecrab. Keep the old
branch for the releases that use it.

### rusty_vp9 (writes WebM video)

- Original: the VP9 parts of [nanocodec](https://github.com/cribbinsb/nanocodec) 0.14.0, commit
  `7c156ebee`, BSD-3-Clause. It also holds code from other projects. The fork's `THIRD_PARTY.md`
  names them.
- This fork is cut down and has its own encoder for finished recordings, so it does not follow the
  original by merges. When the original fixes a fault in a part that we use, make the same fix here.
- Our additions: the encoder for finished recordings, the WebM file writer, a writer for pictures
  that are coded already, and a change to the index of the file so that a jump shows the correct
  picture.

Tests after a change: `cargo test --release` in the fork, then save a recording as WebM in
Sharecrab and play it, and build with `--no-default-features`.

Sharecrab also uses nanocodec itself from crates.io on Linux. That is a separate version. One part
of it is changed: see below.

### nanocodec-analysis (looks for movement in a recording, Linux)

- Original: the part with this name of [nanocodec](https://github.com/cribbinsb/nanocodec) 0.14.0,
  BSD-3-Clause.
- It is on the branch `scroll-hint` of rusty_vp9. This branch does not share its history with `main`.

| Change | Why |
|---|---|
| `motion::expect`: the caller tells how far the picture moved | The search looks only 16 rows up and down. A page that scrolls faster was blurred |

To take a newer nanocodec: this part must have the same version as the other parts. Make a new
branch whose first commit is the part as crates.io has it. Then apply our commit with
`git cherry-pick`. Run `cargo test --release --all-features` in it, and in Sharecrab the tests of
`src/mf/linux`. If a new version finds fast scrolls itself, drop the fork and `scrolls.rs`.

## Sources of other projects

GPUI takes two libraries from Git on Linux. We do not change them.

| Library | Address | Original |
|---|---|---|
| zed-font-kit | `zed-industries/font-kit` | [servo/font-kit](https://github.com/servo/font-kit) |
| zed-xim, xim-ctext, xim-parser | `zed-industries/xim-rs` | [Riey/xim-rs](https://github.com/Riey/xim-rs) |

Their commits change only when GPUI moves.

## If a source disappears

A build needs crates.io and these six Git addresses. crates.io does not remove published
versions, but a Git address can go away.

- Before it happens: for each release, run `cargo vendor` and keep the result in two places. It
  holds the source of every library, also from Git.
- If an address is gone: take the library from that copy, or from the folder `git/checkouts` in
  Cargo's home folder on a computer that built Sharecrab. Put it in a repository of our own.
  Then point `Cargo.toml` to it and add the new address to `deny.toml`:
  - For GPUI, change the address in the three `gpui` lines under `[patch.crates-io]`.
  - For another library that `Cargo.toml` names, change the address in its line.
  - For a library that only GPUI names, add a `[patch."<old address>"]` part.
- Run `cargo fetch` once without `--locked`, so that `Cargo.lock` gets the new address. Check that
  nothing else changed in it.
- An old release names the old address. Make the same changes to build it again.
