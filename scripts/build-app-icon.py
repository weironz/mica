# /// script
# dependencies = ["resvg-py==0.5.0"]
# ///
"""Rasterize the canonical Mica SVG at every size used by the Windows shell."""

import argparse
import struct
from pathlib import Path

from resvg_py import svg_to_bytes


ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "assets/mica-logo.svg"
OUTPUT = ROOT / "clients/mica_rust/assets/app_icon.ico"
SIZES = (16, 24, 32, 48, 64, 128, 256)


def icon_bytes():
    header = struct.pack("<HHH", 0, 1, len(SIZES))
    entry = struct.Struct("<BBBBHHII")
    offset = len(header) + entry.size * len(SIZES)
    directory = bytearray(header)
    images = bytearray()
    for size in SIZES:
        png = svg_to_bytes(svg_path=str(SOURCE), width=size, height=size, skip_system_fonts=True)
        # An ICO directory encodes a 256-pixel side as zero.
        side = size % 256
        directory.extend(entry.pack(side, side, 0, 0, 1, 32, len(png), offset))
        images.extend(png)
        offset += len(png)
    return directory + images


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify the committed icon")
    args = parser.parse_args()
    icon = icon_bytes()
    if args.check:
        if OUTPUT.read_bytes() != icon:
            parser.exit(1, "Icon differs from the SVG. Run pipx run scripts/build-app-icon.py\n")
        print("Windows icon matches the SVG at all seven sizes")
    else:
        OUTPUT.write_bytes(icon)
