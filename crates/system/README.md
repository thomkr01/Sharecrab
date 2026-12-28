# System module

This module does what Sharecrab needs from the system, from pictures of the
screens to installing itself. It has one folder for each system. Today that is
Linux.

## Rules that keep the systems apart

1. Shared code never names a system. It calls the parts in the table below and
   uses the types in `lib.rs`. It has no `cfg` for a system.
2. Each system has its own folder with the same small set of functions. Only
   `lib.rs` chooses the folder. One folder never uses another.
3. A folder that has more than one way makes the choice inside, at run time.
   On Linux, `session()` in `linux/mod.rs` chooses between Wayland and X11.
4. Each part says what it can do before the app offers it. `can()` answers
   `Yes`, `No` or `WhenInstalled`. The app hides or explains what it cannot do.
5. A function never reports success for a thing that it did not do. If there is
   no way, it returns an error. There are no empty stand-ins that return `Ok`.
6. A new system starts with all functions of the set. The compiler finds a
   missing one, because the shared code uses it.
7. Each build checks all systems. A change for one system does not go in while
   another one does not compile or its tests fail.

## The set of functions

| Part | Functions |
| --- | --- |
| `screens` | `can()`, `list()`, `main()`, `picture(pointer)`, `can_follow()`, `part(screen, place)` |
| `film` | `can()`, `can_point()`, `open(screens, pointer, called_off)`, `take_back()`, then for each screen `look()`, `read(part, into, stride)` or `hold(part, then)`, and `pointer()`; for one window `sees_windows()`, `of_window(seen, place, pointer)`, `can_choose()`, `chosen(pointer, called_off)`, `chosen_picture(pointer)` |
| `gnome` | `can()`, `state()`, `set(on)`, `settle()` |
| `behind` | `can()`, `Watch::new(window, around, waker)`, then `next()` |
| `blur` | `can()` |
| `sound` | `microphones()`, `speakers()`, `listen(to)`, then `rate()` and `next(wait)`; `Speaker::new(rate, channels)`, `write(samples)`, `left()`, `empty()`, `pause(paused)` |
| `camera` | `names()`, `read(name, best, stop, each)` |
| `wheel` | `can()`, `Wheel::new(screen)`, `pointer()`, `point_at(x, y)`, `turn(steps, sideways)`, `held()` |
| `outline` | `can()`, `Outline::new(screen, colours, thick)`, `show(part)` |
| `keys` | `can()`, `listen(keys, heard)` |
| `locked` | `watch()`, `Watch::is_locked()`, `Watch::locked_since()`, `Watch::last_locked()`, `Watch::last_lock()` |
| `leave` | `listen(leaver)`, `hold(why)` |
| `awake` | `keep(why)`: the screen stays on until its answer is dropped |
| `clipboard` | `copy_text(program, text)`, `copy_picture(program, png)`, `copy_file(program, file)`, `keep()`, `formats()` |
| `drag` | `can()`, `offer(files)` |
| `tray` | `can()`, `show(icon, tip, menu, chosen)`, `Shown::renew(icon, tip, menu)` |
| `folders` | `list()` |
| `autostart` | `can()`, `is_on()`, `set(on, program)` |
| `secrets` | `can()`, `keep(name, secret)`, `kept(name)`, `forget_all()` |
| `open` | `open(target)`, `show_in_folder(file)` |
| `print` | `can()`, `picture(title, image)` |
| `trash` | `can()`, `put(file)` |
| `notices` | `can()`, `show(title, text, picture, clicked)`, `offer(title, text, buttons, pressed)` |
| `front` | `can()`, `window()`, `list()`, `can_change(change)`, `change(id, change, on)` |
| `viewer` | `is_offered()`, `is_offered_for(kinds)`, `offer(kinds)` |
| `windows` | `can()`, `above()`, `screens()`, `places()`, `front()`, `pointer()`, `pointer_moves(moved)`, `Presses`, `Keyboard::give_to(window)` |
| `around` | `can()`, `can_point()`, `windows()`, `places()`, `front()`, `picture(pointer)`, `list()`, `raise(id)`, `touch()` |
| `ring` | `can()`, `Ring::new(draw, ended)` |
| `backdrop` | `can()`, `front()` |
| `instance` | `claim(name, arguments, heard)`, `keep_out(name)` |
| `install` | `program()`, `is_installed_copy()`, `is_packed()`, `install(folder)`, `prepare(folder)`, `put_in(folder)`, `settle()`, `unpack(package, sha256)`, `remove_unpacked()`, `uninstall(keep)` |

`picture()`, `listen()`, `keep()`, `kept()` and `forget_all()` can wait for the
person, because the desktop can ask a question. Do not call them on the thread
that draws. `notices::show()`, `open()` and `install()` can take some seconds. Keep the values from
`listen()` and `show()` for as long as they must work.
After `Heard::Ended`, call `listen()` again. The clipboard has no `can()`,
because copying itself fails if there is none.

On Linux the program that copied something hands it out itself. So each copy
starts `program`, which is Sharecrab, with `clipboard::KEEP` as its first argument.
It must then only call `keep()`. That process has no window, and holds neither
the name of the running copy, an icon nor a hotkey. It ends when something else is
copied. What was copied thus stays when Sharecrab ends.

## How Linux does it

| Part | Wayland | X11 |
| --- | --- | --- |
| Pictures | Copy from the compositor, else the desktop portal: `ScreenCast`, else `Screenshot` | `GetImage` |
| One part of a screen, many times a second | Copy from the compositor | `GetImage` |
| Main screen | KDE's order of the screens, GNOME's `DisplayConfig`, else the one at the corner | RandR's primary monitor |
| Screen is locked | `LockedHint` of `logind`, `ScreenSaver` of the desktop, or a locker that runs | The same |
| Film of a screen | Desktop portal: `ScreenCast`, kept open. Not for Sway | Not made |
| Film of one window | Sway from 1.12: `ext-image-copy-capture`. GNOME with our extension: `ScreenCast` of Mutter. Else the person chooses it in the list of the desktop portal | Its picture that the X server keeps (`Composite`) |
| What is behind our window | KDE from Plasma 6.6: `zkde_screencast`, without our own windows. Sway from 1.12: `ext-image-copy-capture` of each window, and the wallpaper | Pictures of the windows (`Composite`, `Damage`, `RENDER`) |
| Blur behind our window | From the desktop, where it has it | Not made |
| Camera | The kernel (V4L2), else PipeWire | The same |
| Wheel and pointer | `wlr-virtual-pointer` | `XTEST` |
| Outline around a part | `wlr-layer-shell` with subsurfaces | Window with a hole (`SHAPE`) |
| Hotkeys | Desktop portal: `GlobalShortcuts` | `GrabKey` |
| Clipboard | `data-control`, else Xwayland | X11 selection |
| Drag files out | In GPUI | XDND |
| Tray | `StatusNotifierItem` | `StatusNotifierItem` |
| Start with the system | File in `~/.config/autostart` | The same |
| Secrets | Secret Service (GNOME Keyring, KWallet) | The same |
| Open, show in folder | `xdg-open`, `FileManager1` | The same |
| Recycle bin | Desktop portal: `Trash` | The same |
| Messages | `org.freedesktop.Notifications` | The same |
| Window in front | `wlr-foreign-toplevel`, KDE's window list, our extension in GNOME | `_NET_ACTIVE_WINDOW` |
| Other windows on top or without a border | The same lists | `_NET_WM_STATE` |
| Our windows above all others | `wlr-layer-shell`, else such windows of the X server of the desktop (GNOME) | Windows without a window manager |
| One copy | Lock file and socket | The same |
| Places of all windows | Sway's socket, a script in KWin, our extension in GNOME | Window manager's list |
| Pointer, without a window of ours below it | A copy of the pointer (`ext-image-copy-capture`), a script in KWin, our extension in GNOME | `QueryPointer`, `XInput` |
| Ring around the pointer | `wlr-layer-shell` | A window that clicks go through (`SHAPE`) |
| Window over white and over black | Not possible | A window right behind it |
| Keyboard for a window | Not needed | `SetInputFocus` |
| End of the session | Session manager of GNOME, `XSMP` (KDE), else logind; signals | The same (Xfce has `XSMP`) |
| Files from the file manager | A second `.desktop` file, with their kinds | The same |

## The end of the session

A sign-out is held in the way that the session manager has. GNOME and its
relatives show the reasons of all programs and let the person choose. With `XSMP`
the program calls the sign-out off. Where no session manager is, such as on Sway,
logind refuses a shutdown and names the reason, but signing out just ends the
session: the program then has only the time until it is stopped.

## The package

`install` puts the program in `~/.local/bin`, with its `.desktop` file, icon and
licence texts under `~/.local/share`. The right-click menu of the icon gets
the line "Uninstall Sharecrab", which starts `sharecrab --uninstall`. The
program must then ask the person before it calls `uninstall`.
`install` does three steps. `prepare` puts the new program beside the old one and
starts it there once with `--version`. `put_in` swaps the two. `settle` writes the
`.desktop` file. An update does the same steps one by one, so that the old program
can come back between them. `unpack` checks the SHA-256 sum of a downloaded package
first.
`uninstall` removes all of that, the cache and the sign-ins. Settings and
pictures stay. The program must answer `--version` with success.

A distribution can pack Sharecrab too, and then brings its updates itself. It adds
the empty file `/usr/share/sharecrab/packed` for a program in `/usr/bin`. With that
file, `is_packed` is true and Sharecrab does not look for updates.

On KDE, only the installed program gets the list of windows, because KDE reads
that right from its `.desktop` file.

The desktop portal is the same on all Wayland desktops. Only the places of windows
have no common way. `sway.rs`, `kwin.rs` and `gnome` ask these three desktops, and no
other file knows them. KWin runs a small script (`kwin.js`), which answers over D-Bus and
is then removed.

GNOME needs an extension for that. The person switches it on with `gnome::set()`, which
writes its files into `~/.local/share/gnome-shell/extensions`. GNOME finds a new
extension only at the next sign-in. `gnome::settle()` then switches it on, so call that at each
start. It also brings the files to the version of the program. `uninstall` removes them. The
extension answers on D-Bus, and only the program whose path is in the file `program` beside it.
It sends nothing by itself. It works with GNOME 45 to 51.
Without the extension, `film::chosen()` opens the list of the desktop, and the person chooses
a window there.

Sway and its relatives hand out copies of their screens. That is the quickest way,
it asks nothing, and each screen comes in its own pixels. `copy.rs` uses the
standard protocol `ext-image-copy-capture`, or the older `wlr-screencopy` if there
is no other. The portal of Sway packs each picture into a PNG file first, which
takes seconds. GNOME and KDE have neither protocol, so the portal does it there.

In the portal, `ScreenCast` comes first. It asks one time for each set of screens, it does not
flash, and each screen comes in its own pixels. The answer is kept in
`~/.local/state/sharecrab/screens`. `Screenshot` is for desktops whose portal
shares only one screen at a time.

A film is the same sharing, kept open. PipeWire brings a picture only when
something changed. The newest one stays in the desktop's memory and is copied
when `read()` asks for it. A film ends with an error if the person stops the
sharing or if the screen gets another size.

A film can tell where the pointer is. For that the desktop shares the screens a
second time, without reading their pictures, as it sends fewer of them when it
tells the place too. Sway tells the place only of a pointer that it does not
paint into the pictures, so the film draws the pointer itself.

The portal knows an app by its `.desktop` file. The file must have the name
`io.github.thomkr01.Sharecrab.desktop`, and it must be in
`~/.local/share/applications` or in a system folder. Without it there are no
hotkeys on Wayland.

Most cameras are read from the kernel. That works on every desktop, without a
service, and the kernel says why a camera cannot be opened. The desktop portal
has a way too, but it gives the same pictures with fewer answers. Some laptops
have a camera of which the kernel gives only the raw data of the sensor.
PipeWire makes pictures of that, so its cameras are used for these. A camera is
on only while `read()` runs.

## Limits

- A plain locker such as `swaylock` or `i3lock` tells nobody of the lock. It is known by
  the name of its program, which is looked for once a second. An unknown one is not noticed.
- A screen saver that shows without a lock counts as locked, because it covers the
  screen too.
- GNOME does not end a film when it locks. The film then shows the locked screen.
- Sway has no `GlobalShortcuts`. There `keys::can()` is `No`. The person can
  bind a key in Sway's own settings to start Sharecrab.
- GNOME keeps `Print` for itself but reports it as bound. The person must free
  it in the settings of GNOME.
- KDE reports Ctrl+Shift with a number as bound, but it does not arrive.
- With `Screenshot`, which is the last way, a screen is not sharp if its scale is not a whole number, or is smaller
  than the largest one.
- GNOME and KDE let no program copy one part of a screen quickly. There
  `screens::can_follow()` is `No`, and a film takes its place. They also ask the
  person before a program turns the wheel, so `wheel::can()` is `No`.
- GNOME does not tell a film that its screen was switched off. The last picture
  stays. Look at `screens::list()` if that matters.
- Wayland does not tell which keys are held, or where the pointer is. There
  `Wheel::held()` and `Wheel::pointer()` give `None`.
- `behind` keeps no picture of a window that is not on a screen, and makes none when nothing changes.
  KDE gives its streams only to a program whose `.desktop` file asks for them. An older Plasma has
  our own window in its streams, so there it is `No`.
- On Sway, `behind` knows only a wallpaper that `swaybg` shows. Sway does not tell when a floating
  window moves, so while ours floats, it is asked ten times a second.
- On X11, the shadows that a compositor paints around windows are not in the picture.
- GNOME has a tray only with an extension. Ubuntu has it by default.
- On X11, a hotkey stays on its key when the person changes to another keyboard
  layout. Call `listen()` again to follow the new layout.
- X11 pictures need a colour depth of 24 bits.
- The program needs `libpipewire-0.3.so.0` to start.
- The recycle bin refuses a file that is read-only and a link. The app then
  asks before it deletes.
- GNOME on Wayland tells no program which window is in front, where windows are, or
  each new place of the pointer. Without our extension, `around` only tells the screen with
  the pointer. `ring` cannot do anything there.
- GNOME draws a filmed window with the scale of its screen rounded up, but tells the size
  without that. `film/steady.rs` corrects it, also for the pointer, and the film keeps the scale
  that it began with. A window from the list of GNOME can still be cut off: if it is wider than
  half of a coarse screen and goes to one with twice the scale, GNOME sends only a part of it.
  If it is maximized as it goes there or comes back, nothing tells its scale, and its size can be wrong.
- A window that the person chose in the list of the desktop has no name and no place.
- Wayland does not tell that a mouse button is held in another window. The ring then
  stays as it is.
- On Sway and others with the wlroots list, the program name comes from the window's
  own id.
- A window manager such as Sway starts nothing from the `autostart` folder by
  itself. There `autostart::can()` is `No`.
- A desktop without a password store keeps no sign-ins. There is no other place
  for them.
