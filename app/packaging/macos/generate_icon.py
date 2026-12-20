#!/usr/bin/env python3
"""Generate the macOS application icon for Ferrite RDP."""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets"
SIZE = 4096


def mix(a: tuple[int, int, int], b: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def gradient() -> Image.Image:
    small = 64
    image = Image.new("RGB", (small, small))
    draw = ImageDraw.Draw(image)
    start = (10, 17, 31)
    middle = (7, 89, 133)
    end = (13, 148, 136)
    for y in range(small):
        for x in range(small):
            t = (x + y) / (2 * (small - 1))
            color = mix(start, middle, t / 0.55) if t < 0.55 else mix(middle, end, (t - 0.55) / 0.45)
            draw.point((x, y), fill=color)
    return image.resize((SIZE, SIZE), Image.Resampling.BICUBIC)


def rounded_mask(margin: int, radius: int) -> Image.Image:
    mask = Image.new("L", (SIZE, SIZE), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [margin, margin, SIZE - margin, SIZE - margin],
        radius=radius,
        fill=255,
    )
    return mask


def draw_monitor(image: Image.Image) -> None:
    draw = ImageDraw.Draw(image)
    screen_width = int(SIZE * 0.62)
    screen_height = int(SIZE * 0.42)
    left = (SIZE - screen_width) // 2
    top = int(SIZE * 0.245)
    right = left + screen_width
    bottom = top + screen_height
    radius = int(SIZE * 0.05)
    inset = int(SIZE * 0.027)

    draw.rounded_rectangle(
        [left, top, right, bottom],
        radius=radius,
        fill=(236, 248, 252, 245),
    )
    draw.rounded_rectangle(
        [left + inset, top + inset, right - inset, bottom - inset],
        radius=int(radius * 0.72),
        fill=(8, 15, 28, 255),
    )
    draw.rounded_rectangle(
        [left + inset * 2, top + inset * 2, right - inset * 2, top + inset * 2 + int(SIZE * 0.055)],
        radius=int(radius * 0.45),
        fill=(20, 184, 166, 70),
    )

    stand_top = bottom + int(SIZE * 0.012)
    stand_width = int(SIZE * 0.16)
    draw.rounded_rectangle(
        [(SIZE - stand_width) // 2, stand_top, (SIZE + stand_width) // 2, stand_top + int(SIZE * 0.028)],
        radius=int(SIZE * 0.012),
        fill=(236, 248, 252, 235),
    )
    base_width = int(SIZE * 0.32)
    draw.rounded_rectangle(
        [
            (SIZE - base_width) // 2,
            stand_top + int(SIZE * 0.022),
            (SIZE + base_width) // 2,
            stand_top + int(SIZE * 0.052),
        ],
        radius=int(SIZE * 0.014),
        fill=(236, 248, 252, 235),
    )

    cx = int(SIZE * 0.49)
    cy = int(SIZE * 0.465)
    pointer = [
        (cx - int(SIZE * 0.028), cy - int(SIZE * 0.085)),
        (cx - int(SIZE * 0.028), cy + int(SIZE * 0.060)),
        (cx - int(SIZE * 0.004), cy + int(SIZE * 0.033)),
        (cx + int(SIZE * 0.017), cy + int(SIZE * 0.088)),
        (cx + int(SIZE * 0.041), cy + int(SIZE * 0.073)),
        (cx + int(SIZE * 0.020), cy + int(SIZE * 0.021)),
        (cx + int(SIZE * 0.052), cy + int(SIZE * 0.012)),
    ]
    draw.polygon(pointer, fill=(248, 252, 255, 255), outline=(5, 12, 24, 255), width=int(SIZE * 0.004))


def draw_lock_badge(image: Image.Image) -> None:
    draw = ImageDraw.Draw(image)
    radius = int(SIZE * 0.095)
    cx = int(SIZE * 0.725)
    cy = int(SIZE * 0.635)

    shadow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).ellipse(
        [cx - radius, cy - radius, cx + radius, cy + radius],
        fill=(0, 0, 0, 120),
    )
    image.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(int(SIZE * 0.012))))

    draw.ellipse(
        [cx - radius, cy - radius, cx + radius, cy + radius],
        fill=(245, 158, 11, 255),
        outline=(255, 219, 150, 255),
        width=int(SIZE * 0.006),
    )

    body_width = int(radius * 1.02)
    body_height = int(radius * 0.78)
    body_left = cx - body_width // 2
    body_top = cy - int(radius * 0.05)
    draw.rounded_rectangle(
        [body_left, body_top, body_left + body_width, body_top + body_height],
        radius=int(radius * 0.16),
        fill=(255, 255, 255, 255),
    )
    arc_box = [
        cx - int(radius * 0.36),
        cy - int(radius * 0.58),
        cx + int(radius * 0.36),
        cy + int(radius * 0.04),
    ]
    draw.arc(arc_box, start=180, end=360, fill=(255, 255, 255, 255), width=int(SIZE * 0.014))
    keyhole_radius = int(radius * 0.08)
    draw.ellipse(
        [
            cx - keyhole_radius,
            body_top + int(body_height * 0.35) - keyhole_radius,
            cx + keyhole_radius,
            body_top + int(body_height * 0.35) + keyhole_radius,
        ],
        fill=(180, 83, 9, 255),
    )


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    canvas = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    margin = int(SIZE * 0.085)
    radius = int(SIZE * 0.225)

    shadow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        [margin, margin + int(SIZE * 0.022), SIZE - margin, SIZE - margin + int(SIZE * 0.022)],
        radius=radius,
        fill=(0, 0, 0, 150),
    )
    canvas.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(int(SIZE * 0.03))))

    mask = rounded_mask(margin, radius)
    background = gradient().convert("RGBA")
    background.putalpha(mask)
    canvas.alpha_composite(background)

    draw_monitor(canvas)
    draw_lock_badge(canvas)

    icon = canvas.resize((1024, 1024), Image.Resampling.LANCZOS)
    icon.save(ASSETS / "AppIcon.png")

    iconset = ASSETS / "AppIcon.iconset"
    iconset.mkdir(exist_ok=True)
    variants = {
        "icon_16x16.png": 16,
        "icon_16x16@2x.png": 32,
        "icon_32x32.png": 32,
        "icon_32x32@2x.png": 64,
        "icon_128x128.png": 128,
        "icon_128x128@2x.png": 256,
        "icon_256x256.png": 256,
        "icon_256x256@2x.png": 512,
        "icon_512x512.png": 512,
        "icon_512x512@2x.png": 1024,
    }
    for name, size in variants.items():
        icon.resize((size, size), Image.Resampling.LANCZOS).save(iconset / name)
    print(ASSETS / "AppIcon.png")
    print(iconset)


if __name__ == "__main__":
    main()