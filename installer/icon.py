# Draws the app's logo: python installer/icon.py  ->  nesos.svg, nesos.ico
# The README's world (docs/media/make.py): an orange sun, a palm island in front of it, its light
# cut into bands on the water. Needs Pillow, and Edge to turn the drawing into pixels.
import io, os, subprocess, tempfile
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
LEAVES = ("M0 4Q-32 -38-70 2Q-32 -8 0 4z", "M0 2Q-42 0-46 50Q-24 18 0 2z", "M0 4Q32 -36 70 4Q32 -8 0 4z",
          "M0 2Q42 2 44 52Q22 20 0 2z", "M-4 4Q-10 -40 32 -52Q12 -26 6 4z")

def palm(x, y, s, bold):
    leaves = "".join(f'<path d="{d}"/>' for d in LEAVES)
    # `bold` thickens the palm all round, for the sizes where it would be thinner than a pixel
    return (f'<g transform="translate({x} {y}) scale({s})" fill="#000" stroke="#000" stroke-width="{bold}" stroke-linejoin="round">'
            f'<path d="M-6 0Q-15 48-20 100H1Q0 48 7 0z"/>{leaves}</g>')

def logo(small):
    """`small`: up to 24 px. The sun fills more of the tile, and there is one gap on the water."""
    if small:
        sun, tree = '<circle cx="128" cy="130" r="112"', palm(118, 66, .84, 7)
        cut = '<path d="M0 184Q66 142 122 144Q190 146 256 184V200H0z"/>'
    else:
        sun, tree = '<circle cx="128" cy="130" r="100"', palm(117, 79, .69, 0)
        cut = ('<path d="M20 170Q74 134 122 136Q186 138 236 170V180H20z"/>'
               '<rect y="192" width="256" height="8"/><rect y="211" width="256" height="10"/>')
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256">
<linearGradient id="tile" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2a1a1c"/><stop offset="1" stop-color="#120b0d"/></linearGradient>
<linearGradient id="sun" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffc66f"/><stop offset="1" stop-color="#f0701c"/></linearGradient>
<mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="256" height="256"><rect width="256" height="256" fill="#fff"/>{cut}{tree}</mask>
<rect width="256" height="256" rx="60" fill="url(#tile)"/>{sun} fill="url(#sun)" mask="url(#cut)"/>
</svg>
'''

def pixels(svg, side=1024):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        page, shot = os.path.join(d, "p.html"), os.path.join(d, "p.png")
        with open(page, "w", encoding="utf-8") as f:
            f.write(f'<style>*{{margin:0}}svg{{display:block;width:{side}px}}</style>{svg}')
        subprocess.run([EDGE, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
                        "--default-background-color=00000000", f"--window-size={side},{side + 200}", f"--user-data-dir={d}\\edge",
                        f"--screenshot={shot}", "file:///" + page.replace("\\", "/")], check=True, capture_output=True, timeout=60)
        with open(shot, "rb") as f:
            return Image.open(io.BytesIO(f.read())).convert("RGBA").crop((0, 0, side, side))

with open(os.path.join(HERE, "nesos.svg"), "w", encoding="utf-8", newline="\n") as f:
    f.write(logo(False))
big, small = pixels(logo(False)), pixels(logo(True))
sizes = (256, 128, 64, 48, 40, 32, 24, 20, 16)
shots = [(small if s <= 24 else big).resize((s, s), Image.LANCZOS) for s in sizes]
shots[0].save(os.path.join(HERE, "nesos.ico"), sizes=[(s, s) for s in sizes], append_images=shots[1:])
