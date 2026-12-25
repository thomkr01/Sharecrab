# Area picker

This crate shows the frozen screens and lets the person choose a part of them.
It gives back the chosen area and its picture.

    let pictures = sharecrab_linux::screens::picture(false)?;  // not on the drawing thread
    let windows = sharecrab_picker::windows();  // not on the drawing thread
    let picked = sharecrab_picker::pick(pictures, windows, wheel, draws, look, cx).await?;

`None` means that the person called it off.

With `wheel`, a turn of the wheel during a drag takes the area at once. The
result then has the direction of that turn, for a scrolling capture.

With `draws`, the key D switches drawing on and off. The windows then stay open
after the choice, and `stays` lets the app show its own view over the chosen area.
The app must close them.

`pick_live` shows the screens as they are while the person chooses. It gives back
only the area.

`pick_colour` shows the same pictures and gives back the colour of one pixel:
a click or Enter takes the pixel that the arrow keys or the mouse point at.

## Its parts

| File | What it does | Knows GPUI | Knows the system |
| --- | --- | --- | --- |
| `look.rs` | All colours, sizes and words, each named once | no | no |
| `desk.rs` | Screens, scales and places. Cuts the picture | no | no |
| `picking.rs` | The mouse, the keys and what is chosen | no | no |
| `scene.rs` | What one screen shows, as plain data | no | no |
| `draw.rs` | Draws a scene and passes on the mouse and the keys | yes | no |
| `open.rs` | Puts the windows over the screens | yes | yes |
| `stay.rs` | Closes them after the choice, or keeps them for drawing | yes | no |

The tests in `tests/logic.rs` need no window. They use only the first four files.

The places of the windows and the keyboard on X11 come from the system module
(`sharecrab_linux::around` and `sharecrab_linux::windows`).

## Rules

1. A place is counted in the pixels of one screen. `Desk` changes it to another
   screen. Do not add pixels of two screens.
2. The pixels of the finest screen in the area are kept. Coarser screens are made larger.
3. All windows share one `Picking`. A window draws itself again only when its
   scene is different.
4. A new size or colour gets a name in `look.rs`.

## How the windows are put over the screens

- X11: one window over all screens. It takes the keyboard itself and gives it back.
- Wayland with an overlay layer (KDE, Sway): one overlay for each screen.
- Wayland without it (GNOME): one fullscreen window for each screen. A live picker is one
  window of the desktop's X server over all screens there, because GNOME shows nothing behind a
  fullscreen window. A small window of the desktop gets the keys.

The crate tries the overlay and uses fullscreen windows if there is none. It
does not ask for the name of the desktop.

## What the app must do

- Set a fixed limit for large memory blocks at the start. Without it, the C library keeps up to one large picture for each thread.
- Do not open two pickers at the same time.
- Let `pick` run to its end. If its task is dropped before, the windows stay open.

## Not in this version

The place of a click is not given back.
