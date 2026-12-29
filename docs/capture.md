# Capture and record

## Long pages

**Capture › Scrolling capture** makes one picture of a page that is longer than the screen. Sharecrab scrolls the page,
or you scroll it yourself. You choose this in **Settings › Capture**.

You can also turn the wheel while you drag a region. Hold **Shift** to go from side to side on a wide page. The outline
follows the captured part of the page, and the bar shows its height in pixels. You can scroll back, because Sharecrab
adds no row twice. **Reverse** starts automatic scrolling in the other direction.

## Draw before you capture

Use **Capture region and draw**, or press **D** in the area picker. The tools of the editor open beside the region.
Press **Enter** when you are done.

## Capture with a command

On Windows, use `Sharecrab.exe --capture region`, for example in a script or on a key of a keypad. The words are the same as on Linux.

## Recording

Set the pictures per second to 24, 30 or 60 in **Settings › Screen recording › Frame rate**. GIFs have a frame rate of
their own on the same page. GIFs are at most 1280 pixels wide. Select 960 or **Original** in **Width** to change this.
**Smaller GIF files** makes the files about a third to a half smaller, but colours can be slightly different.
There you also turn on the sound, the microphone, the webcam and the ring around the mouse
pointer.

When you stop a recording, a notification shows **Click to open when ready**. Click it, and the recording opens when the
file is complete.

If Sharecrab or the PC stops during a recording, the next start of Sharecrab recovers the recording and puts it into the
Gallery. The last seconds can be missing.

A video with the sound of the PC and your microphone has a mix of both in its first track, so that browsers play both.
Each sound also has a track of its own.

## Replay

Replay keeps the last 15 seconds, 30 seconds or 1 minute of your main screen. It also keeps the sound of the PC. Turn it on in
**Settings › Screen recording › Replay**. Press Ctrl + Shift + F10 to save the last seconds as a video.
Your voice is in it only if you tick **Also in replay** on the Microphone card.

With two or more screens, choose **All screens** on the Replay card to keep each of them. Then you get a video for each
screen, in its own size, and all end at the same moment. The names end in "screen 1", "screen 2" and so on, counted from
left to right. You can connect or remove a screen, and the others go on. More screens need more memory and more work.
The card shows the memory. On Windows, replay cannot keep a screen that is turned.

- The icon of Sharecrab shows a red dot while replay is on.
- Replay stops for a screen recording, and starts again after it.
- Replay keeps nothing while the screen is locked.
- Sharecrab keeps the video in memory and writes no file until you save. But Windows can move memory to its page file,
  or to the disk when the PC hibernates.
- Sharecrab never uploads a saved replay by itself.

## Linux desktops

Each Linux desktop decides what a program can see and do. Sharecrab hides what your desktop does not allow.

| Desktop | Good to know |
| --- | --- |
| X11 desktops, such as Xfce | Hotkeys, the icon in the notification area and glass all work. |
| GNOME | GNOME keeps Print Screen for itself. The first hotkeys are Super + Shift + S (region), F (full screen), W (window) and T (text). Set the hotkeys for recording yourself. Glass needs GNOME 51 or later. GNOME has no notification area. Right-click the icon of Sharecrab among your programs for its menu. |
| KDE Plasma | KDE can ask for your permission before Sharecrab uses the screen. On Wayland, Plasma 6.6 and later have all glasses, and older versions have fewer. |
| Sway | Sway gives programs no hotkeys. Bind keys to commands in the settings of Sway, for example `sharecrab --capture region`. **Settings › Hotkeys** in Sharecrab lists all commands. Glass needs Sway 1.12 or later and a wallpaper from swaybg. |

If your desktop cannot show glass, **Settings › Appearance** tells you why.

### One window on GNOME

GNOME does not tell a program which windows are open. When you capture or record a window there, GNOME shows its own
list, and you choose the window. Sharecrab gets only that window, without what lies over it.

Turn on **Settings › Capture › Let Sharecrab see your windows** to skip that list. This adds a small extension to GNOME.
Sign out and in again once. Then the active window, the list of windows, the window inspector and fullscreen games work
as on other desktops. A click in the area picker takes a window.

The extension answers only Sharecrab and sends nothing anywhere. It goes when you turn it off or remove Sharecrab. If
Sharecrab came from a package of your distribution, turn it off before you remove the package.

### Replay on Linux

On GNOME and KDE, the desktop asks you first if Sharecrab can see your screens. Share all of them. The desktop shows a
sign while replay is on. If you end the sharing there, replay goes off.

Replay knows the locks of the desktops, and lockers such as swaylock and i3lock. It does not stop for a locker that it
does not know.

On Sway, bind a key to `sharecrab --capture replay` to save the last seconds.
