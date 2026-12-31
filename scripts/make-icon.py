#!/usr/bin/env python3
"""Regenerate ZED model-33 logo assets from the committed source artwork.

Source: android-rust-app/icon-source/model-33-dark-219.png
  (models/model-33-dark-219.png from zeno-logo-models-01-57.zip, Carter's pick;
  dark navy->blue gradient squircle, white->light-blue sharp Z, black corners
  outside the squircle.)

Outputs (all derived, no black corners, no squircle edge slivers):
  android-rust-app/res/mipmap-xxxhdpi/ic_launcher.png        legacy 512 full-bleed
  android-rust-app/res/drawable-nodpi/ic_launcher_background.png  adaptive bg 432
  android-rust-app/res/drawable-nodpi/ic_launcher_foreground.png  adaptive fg 432 (Z only)
  rust-ui/assets/logo-model33.png                            in-app About hero 256

Method: crop the squircle bounding box, erode its mask a few px (drops the
anti-aliased edge that showed as thin vertical lines in v4), extend each row's
gradient horizontally into the corners, and blur only the filled corners.
The Z itself is never redrawn or recoloured. Adaptive foreground alpha is
derived against an inpainted background so the Z composites cleanly.
"""
from PIL import Image, ImageFilter
import numpy as np
import os

ROOT = os.path.join(os.path.dirname(__file__), "..")
SRC = os.path.join(ROOT, "android-rust-app/icon-source/model-33-dark-219.png")

im = Image.open(SRC).convert("RGB")
a = np.array(im).astype(np.int32)
mask = a.sum(axis=2) > 30
ys, xs = np.where(mask)
x0, x1, y0, y1 = xs.min(), xs.max() + 1, ys.min(), ys.max() + 1
# inset 10px: drops the squircle AA edge (grey top band / side slivers in v4)
x0, x1, y0, y1 = x0 + 10, x1 - 10, y0 + 10, y1 - 10
crop = a[y0:y1, x0:x1].astype(np.float32)
m = mask[y0:y1, x0:x1]
# erode mask by 3px so the squircle AA edge never survives
for _ in range(3):
    m2 = m.copy()
    m2[1:, :] &= m[:-1, :]
    m2[:-1, :] &= m[1:, :]
    m2[:, 1:] &= m[:, :-1]
    m2[:, :-1] &= m[:, 1:]
    m = m2

h, w = m.shape
full = crop.copy()
filled = ~m
for y in range(h):
    idx = np.where(m[y])[0]
    if len(idx) == 0:
        continue
    lo, hi = idx.min(), idx.max()
    # extend from 14px inside the edge: edge pixels carry AA highlight
    full[y, :lo] = crop[y, min(lo + 14, hi)]
    full[y, hi + 1:] = crop[y, max(hi - 14, lo)]
    # any interior holes (none expected) take nearest valid to the left
    last = crop[y, lo]
    for x in range(lo, hi + 1):
        if m[y, x]:
            last = crop[y, x]
        else:
            full[y, x] = last
# blur only the filled corners so row-extension streaks disappear
blurred = np.array(
    Image.fromarray(full.clip(0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(24))
).astype(np.float32)
# feather the filled/original boundary so no squircle outline survives
feather = np.array(
    Image.fromarray((filled * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(18))
).astype(np.float32) / 255.0
out = full * (1 - feather[..., None]) + blurred * feather[..., None]
artwork = Image.fromarray(out.clip(0, 255).astype(np.uint8))  # full-bleed square

# --- background without Z: interpolate each row across the Z's x-range ---
bright = (crop[:, :, 2] > 130) & (crop[:, :, 0] > 55)
# restrict to interior (exclude squircle edge AA)
inner = np.zeros_like(bright)
inner[150:-150, 150:-150] = bright[150:-150, 150:-150]
zys, zxs = np.where(inner)
zx0, zx1, zy0, zy1 = zxs.min(), zxs.max(), zys.min(), zys.max()
bg = out.copy()
pad = 24
for y in range(h):
    left = out[y, max(zx0 - pad, 0)]
    right = out[y, min(zx1 + pad, w - 1)]
    span = np.arange(zx0 - pad, zx1 + pad + 1)
    t = (span - (zx0 - pad)) / max(len(span) - 1, 1)
    for c in range(3):
        bg[y, zx0 - pad:zx1 + pad + 1, c] = left[c] * (1 - t) + right[c] * t
# soften the inpainted band vertically
bg_img = Image.fromarray(bg.clip(0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(6))
bg = np.array(bg_img).astype(np.float32)
# keep original pixels outside the Z band
band = np.zeros((h, w), bool)
band[:, zx0 - pad:zx1 + pad + 1] = True
bg = np.where(band[..., None], bg, out)
background = Image.fromarray(bg.clip(0, 255).astype(np.uint8))

# --- foreground: Z only, alpha from difference to inpainted background ---
diff = np.abs(out - bg).max(axis=2)
alpha = np.clip((diff - 10.0) / 55.0, 0, 1)
# only inside Z bbox (expanded); kills any residual edge artefacts
gate = np.zeros((h, w), np.float32)
gate[max(zy0 - 6, 0):zy1 + 7, max(zx0 - 6, 0):zx1 + 7] = 1.0
alpha *= gate
a3 = np.maximum(alpha[..., None], 1e-3)
fg_rgb = np.clip((out - (1 - a3) * bg) / a3, 0, 255)
fg = np.dstack([fg_rgb, alpha * 255]).astype(np.uint8)
foreground = Image.fromarray(fg, "RGBA")

def save(img, rel, size):
    path = os.path.normpath(os.path.join(ROOT, rel))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    img.resize((size, size), Image.LANCZOS).save(path)
    print("wrote", rel, size)

save(artwork, "android-rust-app/res/mipmap-xxxhdpi/ic_launcher.png", 512)
save(background, "android-rust-app/res/drawable-nodpi/ic_launcher_background.png", 432)
# adaptive foreground: shrink Z to 80% about centre so its sharp tips stay
# inside circle/squircle masks (visible viewport is the centre 72 of 108dp)
fg_small = foreground.resize((346, 346), Image.LANCZOS)
fg_layer = Image.new("RGBA", (432, 432), (0, 0, 0, 0))
fg_layer.alpha_composite(fg_small, (43, 43))
fg_layer.save(os.path.normpath(os.path.join(
    ROOT, "android-rust-app/res/drawable-nodpi/ic_launcher_foreground.png")))
print("wrote android-rust-app/res/drawable-nodpi/ic_launcher_foreground.png 432 (Z at 80%)")
save(artwork, "rust-ui/assets/logo-model33.png", 256)
print(f"squircle bbox x{x0}..{x1} y{y0}..{y1}; Z bbox x{zx0}..{zx1} y{zy0}..{zy1} (crop coords)")
