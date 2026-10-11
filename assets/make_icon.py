"""Draws the app icon: a white music note on a red badge, on a dark rounded square.

    python3 assets/make_icon.py

Writes assets/icon-128.png (embedded in the program for the window icon),
assets/icon-512.png (a master copy) and assets/icon.ico (embedded in the Windows
executable). Needs Pillow.

The window icon is 128 px on purpose: on X11 a 256 px icon exceeds the protocol's
request size and winit drops it silently, leaving the window without an icon.
"""
import os
from PIL import Image, ImageChops, ImageDraw

S = 2048  # draw large, then scale down for smooth edges
OUT = os.path.dirname(os.path.abspath(__file__))


def vertical_gradient(size, top, bottom):
    img = Image.new("RGB", size)
    px = img.load()
    for y in range(size[1]):
        t = y / (size[1] - 1)
        color = tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
        for x in range(size[0]):
            px[x, y] = color
    return img


def rounded_mask(size, radius):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, size[0] - 1, size[1] - 1], radius, fill=255)
    return mask


def draw():
    # Background: dark rounded square with a faint warm top.
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    background = vertical_gradient((S, S), (0x34, 0x14, 0x1e), (0x13, 0x13, 0x17)).convert("RGBA")
    canvas.paste(background, (0, 0), rounded_mask((S, S), int(S * 0.22)))

    # Badge: red-pink gradient disc.
    d = int(S * 0.70)
    badge = vertical_gradient((d, d), (0xff, 0x62, 0x78), (0xff, 0x2a, 0x4a)).convert("RGBA")
    disc = Image.new("L", (d, d), 0)
    ImageDraw.Draw(disc).ellipse([0, 0, d - 1, d - 1], fill=255)
    canvas.paste(badge, ((S - d) // 2, (S - d) // 2 - int(S * 0.005)), disc)

    # Note, in a 1000x1000 design space centered on the badge.
    note = Image.new("L", (S, S), 0)
    nd = ImageDraw.Draw(note)
    k = S / 1000.0

    def pt(x, y):
        return (x * k, y * k)

    # Stem and a curved flag (two cubic curves enclosing a tapering crescent).
    nd.rectangle([pt(535, 300), pt(580, 640)], fill=255)

    def bezier(p0, p1, p2, p3, steps=48):
        pts = []
        for i in range(steps + 1):
            t = i / steps
            u = 1 - t
            pts.append((
                u**3 * p0[0] + 3 * u**2 * t * p1[0] + 3 * u * t**2 * p2[0] + t**3 * p3[0],
                u**3 * p0[1] + 3 * u**2 * t * p1[1] + 3 * u * t**2 * p2[1] + t**3 * p3[1],
            ))
        return pts

    outer = bezier((535, 300), (650, 320), (760, 420), (705, 575))
    inner = bezier((705, 575), (700, 480), (630, 430), (535, 425))
    nd.polygon([pt(x, y) for x, y in outer + inner], fill=255)

    # Head: a tilted ellipse.
    head = Image.new("L", (S, S), 0)
    hd = ImageDraw.Draw(head)
    cx, cy, rx, ry = 468, 660, 118, 86
    hd.ellipse([pt(cx - rx, cy - ry), pt(cx + rx, cy + ry)], fill=255)
    head = head.rotate(22, center=pt(cx, cy), resample=Image.BICUBIC)
    note = ImageChops.lighter(note, head)

    white = Image.new("RGBA", (S, S), (255, 255, 255, 255))
    canvas.paste(white, (0, 0), note)
    return canvas


def main():
    img = draw()
    big = img.resize((512, 512), Image.LANCZOS)
    big.save(os.path.join(OUT, "icon-512.png"))
    img.resize((128, 128), Image.LANCZOS).save(os.path.join(OUT, "icon-128.png"))
    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    big.save(os.path.join(OUT, "icon.ico"), sizes=sizes)
    print("wrote icon-512.png, icon-128.png, icon.ico")


main()
