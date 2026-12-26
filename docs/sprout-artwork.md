# Breather · sprout study

The website, desktop app and macOS menu bar share one sprout. The artwork
below is the unmodified master, not a preview of the app's background.

| New sprout | Tea | Focus | Rest |
| --- | --- | --- | --- |
| <img src="sprout-v2.png" width="72" alt="Sprout"> | <img src="../ui/cup.png" width="120" alt="Cup"> | <img src="../ui/lamp.png" width="112" alt="Lamp"> | <img src="../ui/cat.png" width="146" alt="Cat"> |

Source: built-in image generation, transparent PNG, style transfer.
References in order: the original `src-tauri/icons/128x128.png` from
commit `1225c55` (before the new sprout was packaged), `ui/lamp.png`,
`ui/cat.png`, `ui/cup.png`. Output: [sprout-v2.png](sprout-v2.png).
The site uses the same file at `dist/assets/sprout.png`.

## Desktop packaging

With project npm dependencies installed and `rsvg-convert` (librsvg) on
the path, run `tools/build-icons.sh` from the repository root. The two
SVG layouts reference this same master PNG. The script inlines it only
in memory, then renders and packages desktop assets with the local Tauri CLI.

- `app-icon.svg` places the complete sprout on a rounded tile in the previous
  app icon's cream (#FEF6EF). The PNG, ICNS and ICO files use that layout.
- `tray-icon.svg` uses only the sprout's alpha, rendered at 8× and reduced to
  44×44 for a smooth, transparent black template. macOS supplies the tint.
- Only the existing desktop sizes are copied back. No artwork, app settings,
  installation or website files are changed by this script.

## Final prompt

Use case: style-transfer. Image 1 edit target: the original Breather two-leaf sprout; images 2, 3 and 4 are exclusively visual references for the matte paper illustration style. Redraw JUST that sprout as a standalone transparent PNG spot illustration for the Breather wordmark. Two broad plump oval leaves, right leaf higher, on a short slightly curved stem in a V. Gentle, asymmetric, open and readable at tiny icon size. Flat, softly mottled dusty sage green leaves and a muted moss stem, like the lamp. Very restrained simple single-stroke veins, softly imperfect die-cut edges like the cat, no outline. Not glossy, no emoji, bevel, sparkle, highlight, gradient or 3D. Square composition, sprout fills ~84% of canvas, centered. NO frame, tile, ground, shadow, text, further characters or objects. Background genuinely transparent.
