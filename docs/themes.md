# Make a theme

A theme gives Sharecrab its colours: the windows, the menu icons, the buttons and the logo. You can
make your own theme in Sharecrab and share it as a theme file.

## Make a theme in Sharecrab

1. Open **Settings › Appearance**.
2. Click **Custom** after the themes. The custom theme starts with the colours of the theme that you
   used before.
3. To start from a different theme, select it in **Start again from…**.
4. Type a name for your theme.
5. Click a colour to change it. The colour wheel opens, and the preview shows the change immediately.
6. A theme has one set of colours for the dark look and one for the light look. Set **Look** to the
   other look to change its colours. If you want one look only, select **Always dark** or
   **Always light** in place of **Dark and light**. Sharecrab then uses this look with your theme,
   and **Look** has no effect.
7. Below **Logo**, select the logo of one of the themes. The logo of the theme that you started from
   is selected first. To use your own logo, click **Your own…** and select an SVG drawing or a
   picture (PNG, JPEG, WebP or BMP). Sharecrab makes it square.

Text, small text, the accent and the icons show their contrast. Text needs a contrast of 4.5:1 or
more on the backgrounds. Sharecrab shows a warning below a colour with a lower contrast. Sharecrab
keeps your colours as they are, also when the contrast is too low.

## Share a theme

- Click **Save as a theme file…** to save your theme. Send the file to other people.
- Click **Open a theme file…** to use a theme file. It replaces your custom theme.

## The theme file

A theme file is a JSON file of at most 512 KB. Each colour has the form `#rrggbb`, for example
`#1a2b3c`. All colours of a look are necessary. Sharecrab does not open a file with a missing or incorrect
colour, and it tells you which colour is wrong. This example has the colours of Peacock:

```json
{
  "name": "My theme",
  "dark": {
    "bg": "#162525", "panel": "#192a2a", "tile": "#1e3232", "tile_hover": "#253d3d",
    "hover": "#203434", "sep": "#213737", "edge": "#152222", "field": "#111c1c",
    "button": "#284141", "button_hover": "#304e4e", "window": "#1c2e2e",
    "text": "#e5e9e9", "weak": "#9daaaa", "accent": "#28bbbb",
    "icons": ["#5fdfa0", "#28bbbb", "#47b1f1", "#8ca6f0", "#b499f3"]
  },
  "light": {
    "bg": "#e6f7f7", "panel": "#f5fcfc", "tile": "#ffffff", "tile_hover": "#e0f5f5",
    "hover": "#c5ecec", "sep": "#a1e0e0", "edge": "#afe4e4", "field": "#ffffff",
    "button": "#caeded", "button_hover": "#afe4e4", "window": "#ffffff",
    "text": "#172020", "weak": "#4a6565", "accent": "#0a7171",
    "icons": ["#177346", "#0a7171", "#0c68a1", "#2d5bdb", "#7045d7"]
  },
  "logo": "peacock"
}
```

A theme with one look has only `dark` or only `light`.

`dark` and `light` have the same names:

| Name | What it colours |
| --- | --- |
| `bg` | The menu on the left, the title bar and the bars of the editor. In the dark look, also the text on accent buttons |
| `panel` | The background of the windows and the page next to the menu |
| `tile` | Cards and gallery tiles |
| `tile_hover` | A card under the pointer |
| `hover` | The selected menu item |
| `sep` | Lines between parts |
| `edge` | The line between the menu and the page, and around tiles |
| `field` | Text boxes |
| `button` | Buttons |
| `button_hover` | A button under the pointer |
| `window` | Menus and dialogs |
| `text` | Text |
| `weak` | Small text below a title |
| `accent` | Main buttons, switches, links and selected items |
| `icons` | Five colours for the menu icons, from top to bottom. Sharecrab adds colours between them. |

`logo` is the id of the theme whose logo you use: `coral`, `ember`, `sunset`, `urchin`, `lagoon`,
`kelp`, `reef`, `silver`, `aurora`, `candy`, `tropic`, `peacock`, `neon`, `berry`, `crimson`,
`rose`, `gold`, `copper`, `jade`, `arctic` or `classic`.

A theme with its own logo has `logo_picture` in place of `logo`: a PNG picture of 256 × 256 pixels,
in base64. Sharecrab writes it when you save a theme with your own logo.

# Make a glass

With **Glass effect** on, the main window lets the screen behind it through. This needs Windows 11,
version 24H2 or later. On Linux, [your desktop](capture.md#linux-desktops) decides. X11 desktops,
KDE Plasma from 6.6 and Sway from 1.12 have all glasses. On GNOME from 51, and on Wayland with an older
KDE Plasma, the desktop makes the blur. There, **Acrylic**, **HyperGlass style** and **Clear water** are
not in the list.

You can use one of the ready-made glasses, or make your own and share it as a glass file. **Light or
dark** below the glasses is a setting of Sharecrab and is not in the file.

1. Open **Settings › Appearance** and set **Glass effect** to on.
2. Click **Custom** after the glasses. Your glass starts as a copy of the glass that you used before.
3. Move the sliders, or type the numbers. The window shows each change immediately.
4. Type a name and click **Save** to keep the glass in the list. You can keep 30 glasses.

Each colour of your theme shows on the glass too. Small differences between its colours give light
surfaces that let the glass through, and strong colours show as they are.

Text stays readable on every glass: if a value would make it too hard to read, Sharecrab shows less of
the screen or changes the colour of the text.

A glass file is a JSON file of at most 512 KB:

```json
{
  "name": "My glass",
  "glass": {
    "blur": 60,
    "opacity": 42,
    "tint": "#1a2b3c",
    "tint_strength": 20,
    "bend": 80,
    "rim": 50,
    "corners": 16,
    "even": 0,
    "grain": 0,
    "saturation": 50,
    "edge": 26
  }
}
```

| Name | What it sets |
| --- | --- |
| `blur` | How soft the screen behind is, from 0 to 100 |
| `opacity` | How solid the window is, from 0 to 100 |
| `tint` | The colour of the glass. Without it, the glass uses the accent of your theme |
| `tint_strength` | How much of that colour the glass has, from 0 to 100 |
| `bend` | How far the edge of the window bends what is behind it, from 0 to 100 |
| `rim` | How bright the edge of the window is, from 0 to 100 |
| `corners` | How round the corners on the glass are, in pixels. The sheet with the page has half of it |
| `even` | How much everything behind gets the same brightness, from 0 to 100. At 100, only its colours are left. A `layered` glass does not use it |
| `grain` | How strong the fine grain on the glass is, from 0 to 100 |
| `saturation` | How strong the colours behind are, from 0 (grey) to 100 |
| `edge` | How wide the bent edge of the window is, in pixels, from 0 to 60 |
| `kind` | How the glass uses these numbers: `plain`, `around` (dark glass dims only what is too bright for text) or `layered` (the last ready-made glass: its `opacity` goes from clear, 0, to tinted, 100). Without it, the glass is `plain` |

Sharecrab uses the value of **Standard** for a number that is missing or is not a number. A number that
is too small or too large becomes the nearest permitted one.
