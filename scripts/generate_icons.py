#!/usr/bin/env python3
"""
Generates high-resolution commercial-grade ClearDiff icon assets for:
- Tauri v2 (Windows .ico, macOS .icns, Linux/Tauri PNGs)
- Web UI favicon (.svg / .png)
- HarmonyOS 5 PC (AppScope & entry layered icons)
"""
import io
import os
import struct
from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TAURI_ICONS = os.path.join(ROOT, "src-tauri", "icons")
HARMONY_APP_MEDIA = os.path.join(ROOT, "harmony-pc", "AppScope", "resources", "base", "media")
HARMONY_ENTRY_MEDIA = os.path.join(ROOT, "harmony-pc", "entry", "src", "main", "resources", "base", "media")
HARMONY_STORE_ASSETS = os.path.join(ROOT, "harmony-pc", "store-assets")
UI_PUBLIC = os.path.join(ROOT, "ui", "public")


def lerp(a: int, b: int, t: float) -> int:
    return int(round(a + (b - a) * t))


def render_master(size: int = 1024, with_bg: bool = True, padding_ratio: float = 0.08) -> Image.Image:
    """Render supersampled ClearDiff icon."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    pad = int(size * padding_ratio)
    x0, y0, x1, y1 = pad, pad, size - pad, size - pad
    w = x1 - x0
    radius = int(w * 0.225)

    if with_bg:
        # Smooth diagonal cobalt-indigo gradient background
        bg = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        px = bg.load()
        for y in range(y0, y1):
            ty = (y - y0) / max(1, (y1 - y0 - 1))
            for x in range(x0, x1):
                tx = (x - x0) / max(1, (x1 - x0 - 1))
                t = 0.55 * ty + 0.45 * tx
                r = lerp(28, 17, t)
                g = lerp(74, 34, t)
                b = lerp(196, 86, t)
                px[x, y] = (r, g, b, 255)

        mask = Image.new("L", (size, size), 0)
        ImageDraw.Draw(mask).rounded_rectangle([x0, y0, x1, y1], radius=radius, fill=255)
        img.paste(bg, (0, 0), mask)

        # Subtle top-left specular inner rim
        rim = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        ImageDraw.Draw(rim).rounded_rectangle(
            [x0 + 3, y0 + 3, x1 - 3, y1 - 3],
            radius=max(1, radius - 3),
            outline=(140, 195, 255, 85),
            width=max(2, size // 180),
        )
        img = Image.alpha_composite(img, rim)
        draw = ImageDraw.Draw(img)

    # Twin comparison document panes (Left & Right)
    cx = size // 2
    pane_w = int(w * 0.345)
    pane_h = int(w * 0.54)
    gap = int(w * 0.085)
    top_y = int(size * 0.23)
    pane_r = max(4, int(size * 0.036))

    lx0, lx1 = cx - gap // 2 - pane_w, cx - gap // 2
    rx0, rx1 = cx + gap // 2, cx + gap // 2 + pane_w
    by = top_y + pane_h

    # Subtle drop shadow
    shadow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    off = max(2, int(size * 0.015))
    sd.rounded_rectangle([lx0 + off, top_y + off, lx1 + off, by + off], radius=pane_r, fill=(8, 15, 40, 110))
    sd.rounded_rectangle([rx0 + off, top_y + off, rx1 + off, by + off], radius=pane_r, fill=(8, 15, 40, 110))
    img = Image.alpha_composite(img, shadow)
    draw = ImageDraw.Draw(img)

    # Left pane (crisp frost-white card)
    draw.rounded_rectangle([lx0, top_y, lx1, by], radius=pane_r, fill=(244, 248, 255, 255))
    # Right pane (crisp frost-white card)
    draw.rounded_rectangle([rx0, top_y, rx1, by], radius=pane_r, fill=(244, 248, 255, 255))

    # Code / diff bars inside both panes
    bar_h = max(3, int(size * 0.032))
    bar_r = bar_h // 2
    inner_pad = int(pane_w * 0.14)
    row_step = int(pane_h * 0.145)
    y_start = top_y + int(pane_h * 0.14)

    left_bars = [
        (0.72, (148, 163, 184, 210)),
        (0.84, (239, 68, 68, 245)),    # Red removed/changed line
        (0.60, (239, 68, 68, 180)),    # Red secondary line
        (0.78, (148, 163, 184, 210)),
        (0.55, (59, 130, 246, 225)),   # Blue aligned block
        (0.68, (148, 163, 184, 200)),
    ]
    right_bars = [
        (0.72, (148, 163, 184, 210)),
        (0.88, (16, 185, 129, 250)),   # Emerald added/resolved line
        (0.66, (16, 185, 129, 195)),   # Emerald secondary line
        (0.78, (148, 163, 184, 210)),
        (0.74, (59, 130, 246, 225)),   # Blue aligned block
        (0.68, (148, 163, 184, 200)),
    ]

    for i, (ratio, col) in enumerate(left_bars):
        ry = y_start + i * row_step
        bw = int((pane_w - inner_pad * 2) * ratio)
        draw.rounded_rectangle([lx0 + inner_pad, ry, lx0 + inner_pad + bw, ry + bar_h], radius=bar_r, fill=col)

    for i, (ratio, col) in enumerate(right_bars):
        ry = y_start + i * row_step
        bw = int((pane_w - inner_pad * 2) * ratio)
        draw.rounded_rectangle([rx0 + inner_pad, ry, rx0 + inner_pad + bw, ry + bar_h], radius=bar_r, fill=col)

    # Center glowing sync/merge badge circle with <-> arrows
    badge_r = int(size * 0.125)
    cy = top_y + pane_h // 2
    draw.ellipse([cx - badge_r - 4, cy - badge_r - 4, cx + badge_r + 4, cy + badge_r + 4], fill=(15, 29, 76, 190))
    draw.ellipse([cx - badge_r, cy - badge_r, cx + badge_r, cy + badge_r], fill=(53, 116, 240, 255), outline=(219, 234, 254, 255), width=max(3, size // 120))

    # Bidirectional compare arrows inside center badge
    aw = int(badge_r * 0.56)
    ah = int(badge_r * 0.24)
    stroke = max(3, int(size * 0.022))

    # Top arrow (->)
    ay1 = cy - int(badge_r * 0.24)
    draw.line([cx - aw, ay1, cx + aw - ah // 2, ay1], fill=(255, 255, 255, 255), width=stroke)
    draw.polygon(
        [(cx + aw, ay1), (cx + aw - int(ah * 1.15), ay1 - ah), (cx + aw - int(ah * 1.15), ay1 + ah)],
        fill=(255, 255, 255, 255),
    )

    # Bottom arrow (<-)
    ay2 = cy + int(badge_r * 0.24)
    draw.line([cx - aw + ah // 2, ay2, cx + aw, ay2], fill=(167, 243, 208, 255), width=stroke)
    draw.polygon(
        [(cx - aw, ay2), (cx - aw + int(ah * 1.15), ay2 - ah), (cx - aw + int(ah * 1.15), ay2 + ah)],
        fill=(167, 243, 208, 255),
    )

    return img


def write_icns(master: Image.Image, out_path: str) -> None:
    """Write a valid macOS .icns container with modern PNG icon types."""
    entries = [
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic13", 256),
        (b"ic14", 512),
    ]
    chunks = []
    for ostype, dim in entries:
        resized = master.resize((dim, dim), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        resized.save(buf, format="PNG")
        data = buf.getvalue()
        chunks.append(ostype + struct.pack(">I", len(data) + 8) + data)

    body = b"".join(chunks)
    header = b"icns" + struct.pack(">I", len(body) + 8)
    with open(out_path, "wb") as f:
        f.write(header + body)


def render_harmony_bg(size: int = 512) -> Image.Image:
    bg = Image.new("RGBA", (size, size), (0, 0, 0, 255))
    px = bg.load()
    for y in range(size):
        ty = y / max(1, size - 1)
        for x in range(size):
            tx = x / max(1, size - 1)
            t = 0.55 * ty + 0.45 * tx
            px[x, y] = (lerp(28, 17, t), lerp(74, 34, t), lerp(196, 86, t), 255)
    return bg


def main() -> None:
    for d in (TAURI_ICONS, HARMONY_APP_MEDIA, HARMONY_ENTRY_MEDIA, HARMONY_STORE_ASSETS, UI_PUBLIC):
        os.makedirs(d, exist_ok=True)

    master = render_master(1024, with_bg=True, padding_ratio=0.075)
    master_full = render_master(1024, with_bg=True, padding_ratio=0.02)
    fg_only = render_master(1024, with_bg=False, padding_ratio=0.14)
    h_bg = render_harmony_bg(1024)

    # Tauri icons
    master.resize((32, 32), Image.Resampling.LANCZOS).save(os.path.join(TAURI_ICONS, "32x32.png"))
    master.resize((128, 128), Image.Resampling.LANCZOS).save(os.path.join(TAURI_ICONS, "128x128.png"))
    master.resize((256, 256), Image.Resampling.LANCZOS).save(os.path.join(TAURI_ICONS, "128x128@2x.png"))
    master.resize((512, 512), Image.Resampling.LANCZOS).save(os.path.join(TAURI_ICONS, "icon.png"))

    # Windows multi-res .ico
    master_full.save(
        os.path.join(TAURI_ICONS, "icon.ico"),
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )

    # macOS .icns
    write_icns(master, os.path.join(TAURI_ICONS, "icon.icns"))

    # UI favicon
    master.resize((64, 64), Image.Resampling.LANCZOS).save(os.path.join(UI_PUBLIC, "favicon.png"))

    # HarmonyOS layered icons (1024x1024 per Huawei AGC spec; 256x256 cold-start icon)
    for target_dir in (HARMONY_APP_MEDIA, HARMONY_ENTRY_MEDIA):
        h_bg.convert("RGB").save(os.path.join(target_dir, "background.png"), optimize=True)
        fg_only.save(os.path.join(target_dir, "foreground.png"), optimize=True)
        master.resize((256, 256), Image.Resampling.LANCZOS).save(os.path.join(target_dir, "start_icon.png"), optimize=True)

    # Huawei AppGallery Connect store icons (full-bleed opaque RGB square, no transparency, no pre-rounded corners)
    store_fg = render_master(1024, with_bg=False, padding_ratio=0.06)
    store_icon_1024 = Image.alpha_composite(h_bg, store_fg).convert("RGB")
    store_icon_1024.save(os.path.join(HARMONY_STORE_ASSETS, "cleardiff_icon_1024x1024.png"), optimize=True)
    store_icon_1024.resize((216, 216), Image.Resampling.LANCZOS).save(
        os.path.join(HARMONY_STORE_ASSETS, "cleardiff_icon_216x216.png"),
        optimize=True,
    )

    print("Generated all ClearDiff icon assets (including 1024x1024 HarmonyOS AGC icons) successfully!")


if __name__ == "__main__":
    main()
