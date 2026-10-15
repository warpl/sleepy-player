"""Draws the Sleepy Player logo: a sleeping crescent moon cradling a play button,
on a night-sky rounded square.

    python3 assets/make_icon.py

Writes assets/icon-128.png (embedded in the program for the window icon and the
top bar), assets/icon-512.png (a master copy) and assets/icon.ico (embedded in
the Windows executable). Needs Pillow.

The window icon is 128 px on purpose: on X11 a 256 px icon exceeds the protocol's
request size and winit drops it silently, leaving the window without an icon.
"""
import math
import os

from PIL import Image, ImageChops, ImageDraw, ImageFilter

S = 2048  # draw large, then scale down for smooth edges
K = S / 1000.0  # the design is laid out on a 1000 x 1000 grid
OUT = os.path.dirname(os.path.abspath(__file__))


def fast_gradient(size, top, bottom):
    """Top-to-bottom gradient built from a 1-pixel-wide strip, much faster."""
    strip = Image.new("RGB", (1, size[1]))
    px = strip.load()
    for y in range(size[1]):
        t = y / max(size[1] - 1, 1)
        px[0, y] = tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
    return strip.resize(size)


def rounded_mask(size, radius):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, size[0] - 1, size[1] - 1], radius, fill=255)
    return mask


def circle_mask(cx, cy, r):
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).ellipse([(cx - r) * K, (cy - r) * K, (cx + r) * K, (cy + r) * K], fill=255)
    return mask


def rounded_polygon_mask(points, radius):
    """A polygon with softened corners, by blurring and re-thresholding."""
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).polygon([(x * K, y * K) for x, y in points], fill=255)
    # Shrink, blur, then threshold: sharp corners become arcs.
    r = radius * K
    mask = mask.filter(ImageFilter.MinFilter(2 * int(r / 2) + 1))
    mask = mask.filter(ImageFilter.GaussianBlur(r * 0.5))
    mask = mask.point(lambda v: 255 if v > 128 else 0)
    mask = mask.filter(ImageFilter.MaxFilter(2 * int(r / 2) + 1))
    return mask.filter(ImageFilter.GaussianBlur(1.2))


def paint(canvas, mask, fill):
    canvas.paste(fill, (0, 0), mask)


def sparkle(canvas, cx, cy, r, color):
    """A four-pointed star."""
    pts = []
    for i in range(8):
        a = math.pi / 4 * i - math.pi / 2
        rad = r if i % 2 == 0 else r * 0.26
        pts.append(((cx + rad * math.cos(a)) * K, (cy + rad * math.sin(a)) * K))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).polygon(pts, fill=255)
    paint(canvas, mask.filter(ImageFilter.GaussianBlur(1.5)), Image.new("RGBA", (S, S), color))


def draw():
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # Night sky: deep indigo at the top, a warmer violet toward the bottom.
    sky = fast_gradient((S, S), (0x1d, 0x1a, 0x45), (0x3b, 0x1f, 0x55)).convert("RGBA")
    canvas.paste(sky, (0, 0), rounded_mask((S, S), int(S * 0.225)))

    # A soft glow behind the moon.
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse([200 * K, 200 * K, 800 * K, 800 * K], fill=(255, 120, 150, 70))
    glow = glow.filter(ImageFilter.GaussianBlur(110 * K / 2))
    canvas = Image.alpha_composite(canvas, glow)
    # Keep everything inside the rounded square.
    clip = rounded_mask((S, S), int(S * 0.225))
    canvas.putalpha(ImageChops.multiply(canvas.getchannel("A"), clip))

    # The crescent: a big disc with a smaller disc taken out of its upper right.
    moon = ImageChops.subtract(circle_mask(450, 530, 318), circle_mask(600, 420, 262))
    moon_fill = fast_gradient((S, S), (0xff, 0xf1, 0xdc), (0xff, 0xb7, 0xc6)).convert("RGBA")
    # A faint lit rim along the outer edge.
    paint(canvas, moon, moon_fill)

    # A closed, sleeping eye and a small smile on the crescent's fat part.
    face = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    fd = ImageDraw.Draw(face)
    ink = (0x5a, 0x2a, 0x4e, 255)
    w = int(15 * K)
    # Eye: a downward arc (a closed lid), lashes curving down.
    ex, ey, er = 292, 585, 52
    fd.arc([(ex - er) * K, (ey - er * 0.55) * K, (ex + er) * K, (ey + er * 0.55) * K], 15, 165, fill=ink, width=w)
    for cap in (15, 165):
        a = math.radians(cap)
        cx = (ex + er * math.cos(a)) * K
        cy = (ey + er * 0.55 * math.sin(a)) * K
        fd.ellipse([cx - w / 2, cy - w / 2, cx + w / 2, cy + w / 2], fill=ink)
    face = face.filter(ImageFilter.GaussianBlur(1.0))
    # Only keep the face where the moon is.
    face.putalpha(ImageChops.multiply(face.getchannel("A"), moon))
    canvas = Image.alpha_composite(canvas, face)

    # The play button, tucked into the moon's cradle.
    cx, cy, h = 592, 442, 134
    tri = [(cx - h * 0.72, cy - h), (cx - h * 0.72, cy + h), (cx + h * 1.05, cy)]
    play = rounded_polygon_mask(tri, 30)
    play_fill = fast_gradient((S, S), (0xff, 0x7a, 0x8e), (0xff, 0x2a, 0x4a)).convert("RGBA")
    # A soft shadow so it lifts off the sky.
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    shadow.paste((20, 5, 40, 120), (int(6 * K), int(10 * K)), play)
    shadow = shadow.filter(ImageFilter.GaussianBlur(12 * K / 2))
    canvas = Image.alpha_composite(canvas, shadow)
    paint(canvas, play, play_fill)

    # Stars, and a drifting "z" for the sleepy part.
    sparkle(canvas, 760, 235, 46, (255, 241, 220, 255))
    sparkle(canvas, 830, 340, 24, (255, 215, 225, 230))
    sparkle(canvas, 215, 250, 28, (255, 215, 225, 200))

    z = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    zd = ImageDraw.Draw(z)
    zc = (255, 236, 214, 255)
    zw = int(17 * K)
    for (x, y, s) in [(690, 130, 46)]:
        pts = [(x - s, y - s * 0.8), (x + s, y - s * 0.8), (x - s, y + s * 0.8), (x + s, y + s * 0.8)]
        pts = [(px * K, py * K) for px, py in pts]
        zd.line(pts, fill=zc, width=zw, joint="curve")
        for px, py in (pts[0], pts[-1]):
            zd.ellipse([px - zw / 2, py - zw / 2, px + zw / 2, py + zw / 2], fill=zc)
    z = z.filter(ImageFilter.GaussianBlur(1.0))
    canvas = Image.alpha_composite(canvas, z)

    return canvas


def main():
    img = draw()
    big = img.resize((512, 512), Image.LANCZOS)
    big.save(os.path.join(OUT, "icon-512.png"))
    img.resize((128, 128), Image.LANCZOS).save(os.path.join(OUT, "icon-128.png"))
    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    big.save(os.path.join(OUT, "icon.ico"), sizes=sizes)
    # macOS wants the whole ladder up to 1024 px (512 px at 2x), made from the big drawing.
    img.resize((1024, 1024), Image.LANCZOS).save(os.path.join(OUT, "icon.icns"))
    print("wrote icon-512.png, icon-128.png, icon.ico, icon.icns")


main()
