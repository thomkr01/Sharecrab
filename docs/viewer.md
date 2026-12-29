# The viewer and the video editor

## Use Sharecrab as your viewer

Turn on **Use the built-in viewer** in **Settings › General**. Sharecrab then opens your captures in its own
viewer. In the Windows setup, the same choice is **Open images and videos in Sharecrab**.

On Windows, Sharecrab also adds itself to **Open with**. File types for which you never chose a program then open in
Sharecrab. For the other types, choose Sharecrab Viewer in **Default apps** of Windows. On Linux, choose Sharecrab Viewer in
**Open with** in your file manager.

Turn the switch off to remove Sharecrab Viewer from **Open with**. On Windows, Sharecrab then gives the file types back to
the programs that opened them before. If Windows still opens a type in Sharecrab, choose another program there.

A copy that you did not install uses the switch only for files that you open in Sharecrab. You can also open one file
directly, for example with `Sharecrab.exe "C:\Pictures\example.jpg"`.

## Look at pictures and videos

Use the arrows at the sides, or the Left and Right keys, to see the other files in the folder. **Edit photo** opens a
picture in the image editor. **Edit video** opens a video in the video editor. **Open file location** shows the file in
its folder.

| Key | What it does |
| --- | --- |
| F, F11 or a double-click | Full screen on and off |
| Esc | Leave the full screen |
| Space | Play and pause |
| Ctrl + C | Copy the picture at full size |
| Ctrl with + or - | Zoom in and out |
| Ctrl + 1 | Show the picture at its real size |
| Ctrl + 0 | Show all of the picture again |
| Delete | Move the file to the Recycle Bin (on Linux, the Trash), after a question |

To read a long capture or to see small details, zoom in with **Ctrl** and the mouse wheel. The wheel then moves the
picture, and you can drag it with the mouse. A pinch zooms too. Animations and videos have no zoom.

## Edit a video

1. Select **Edit video**.
2. Drag the ends of the time line to change the start and the end.
3. To remove a part, select **Split** at its start and at its end. Click the part and select **Delete**. The rest moves
   together.
4. Select **Crop** to keep one part of the picture.
5. Set the volume with the slider beside **Sound**.
6. Select **Save as…** and choose a file type. Sharecrab puts the new file beside the original.

A GIF gets 15 pictures per second and is at most 1280 pixels wide. The original video does not change. If the PC shuts
down before you save, your cuts come back when you open the video again.

## File types

**Pictures:** JPEG, PNG, APNG, GIF, WebP, AVIF, JPEG XL, BMP, TIFF, ICO, SVG, TGA, PNM, QOI, OpenEXR, HDR, DDS and
farbfeld. Sharecrab does not load other files that an SVG names. Very large pictures and animations have memory limits.

**AVIF and JPEG XL:** Sharecrab opens these pictures, but does not write them. The editor saves an edited one as a new
picture. A tool saves the result as JPEG, or as PNG if a part of the picture is transparent.

**iPhone photos (HEIC):** on Windows, you need two parts from the Microsoft Store. **HEIF Image Extension** is free.
**HEVC Video Extensions** costs about one dollar. Sharecrab tells you which one is missing. The converter saves these photos as PNG, JPEG,
WebP, BMP or GIF. Sharecrab for Linux cannot open them, because HEIC uses the patented format HEVC.
[Your own build](building.md#read-iphone-photos) can read them.

**Videos:** MP4, M4V, MOV, MKV, 3GP, WebM, WMV, AVI, MPG, MPEG and M2TS.

- Windows: Sharecrab plays H.264 itself up to 1280 × 720, in MP4 and Matroska files. For larger videos and other formats, it uses the decoders of
  Windows. Some of them are free extensions in the Microsoft Store.
- Linux: Sharecrab plays H.264, VP9 and AV1 itself. It cannot open other formats there, such as HEVC.

Sharecrab cannot play videos with copy protection. It needs no other player and no FFmpeg.
