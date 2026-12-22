#!/usr/bin/env python3
"""Subset assets/fonts/lucide.ttf to the glyphs the app actually uses.

Usage:
    python3 scripts/subset-lucide.py /path/to/full/lucide.ttf

The full font comes from the lucide release (lucide-static font). The
codepoints are scanned from src/**/*.rs ('\\u{eXXX}' literals, the icon
font's private-use range), so adding an icon in src/ui/icons.rs and
re-running this against a full font is all it takes. Requires fontTools
(pip install fonttools). The subset keeps the family name "lucide" the
app looks the font up by, and the ISC license stays in assets/fonts/.
"""
import pathlib
import re
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parent.parent
if len(sys.argv) != 2:
    sys.exit(__doc__)
full = pathlib.Path(sys.argv[1])

codepoints = set()
for rs in (root / "src").rglob("*.rs"):
    for hex_cp in re.findall(r"\\u\{(e[0-9a-fA-F]{3,4})\}", rs.read_text()):
        codepoints.add(int(hex_cp, 16))
if not codepoints:
    sys.exit("no lucide glyphs found under src/")
unicodes = ",".join(f"U+{cp:04X}" for cp in sorted(codepoints))
out = root / "assets/fonts/lucide.ttf"
subprocess.run(
    [
        sys.executable, "-m", "fontTools.subset", str(full),
        f"--unicodes={unicodes}",
        f"--output-file={out}",
        "--layout-features=*",
        "--name-IDs=*",
        "--notdef-outline",
    ],
    check=True,
)
print(f"{len(codepoints)} glyphs -> {out} ({out.stat().st_size} bytes)")
