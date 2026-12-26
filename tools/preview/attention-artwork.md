# Attention illustration

- Shipped asset: `ui/attention.png`.
- Created with the built-in image generation tool (not CLI/API fallback).
- References: unchanged `ui/cup.png`, `ui/lamp.png`, `ui/cat.png`.
- Final: transparent PNG in the same 86px image box as the lamp, within the unchanged 110px character slot. Optical footprint was checked in the 320×420 preview.
- Used only for connection/local-storage problems. Ordinary pause and intentional disconnect keep the existing character. Recovery restores the latest session character.

## Initial prompt

Use case: illustration-story.
Asset type: one new fourth status illustration for Breather's compact macOS app.
Primary request: a gently disconnected small household power plug and matching cord socket, the two ends resting close together with a small clear gap, meaning "needs attention / reconnect". One compact coherent object group, no text.
Input images: the existing cup, lamp and cat are STYLE REFERENCES ONLY, not edit targets. They must remain unchanged. Match their quiet handmade cut-paper/gouache look, extremely restrained paper grain, broad simple shapes without outlines, soft sage green, warm cream and muted taupe. No dramatic lighting, no glossy 3D.
Composition: square transparent PNG, centered group occupying approximately 55% of canvas width and 52% height like the reference lamp/cup, balanced padding all around. Visible object should sit centered slightly below canvas center. Sage green rounded plug housing, cream/taupe matching connector and a short softly curving cord, readable silhouette when displayed at 102 CSS pixels. No background scene.
Constraints: genuine transparent alpha background, not black/white/checkerboard. Same muted saturation and gentle editorial domestic personality as the references. No warning triangle, no red, no exclamation mark, no face, no spark, no scattered decorative accents, no floor shadow, no border, no labels. Produce a single final icon, not a sheet or UI mockup.

## Final composition refinement

Use case: precise-object-edit. Edit ONLY the composition of this disconnected-plug illustration, keeping exactly the same muted sage green, warm cream and taupe palette, paper/gouache texture, flat cut-paper style, two rounded plug and socket shapes and transparent alpha background. Current image is too wide and too low for our small status-icon slot.
Recompose the two halves diagonally: plug at upper-left pointing down-right, socket at lower-right pointing up-left, aligned ends separated by one small clear gap. Short gently bent cords trail back behind each half; no large side loops. Make a compact roughly square group with equal width and height. On the 1024x1024 square canvas the entire visible artwork should fit approximately in the centered rectangle x=245..779 and y=240..784, no visible pixels far outside this area. Center the whole group at (512,512), not low on the page. These composition changes are essential.
Keep same soft colors and original handmade paper texture. No outline, text, warning symbol, spark, drop shadow, scene, or extra objects. Genuinely transparent background, no white box.
