#!/usr/bin/env python3
"""Take the app's icon apart for Linux, whose desktops want each size as a PNG in a
folder of its own.

    icons.py ICON.ico FOLDER NAME    writes FOLDER/48x48/apps/NAME.png and so on
"""

import struct
import sys
import zlib
from pathlib import Path

PNG = b"\x89PNG\r\n\x1a\n"


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def png(bitmap, size):
    """A bitmap of an icon as a PNG: 32 bits a pixel, blue first, from the bottom up."""
    header, bits = struct.unpack_from("<I", bitmap)[0], struct.unpack_from("<H", bitmap, 14)[0]
    if bits != 32:
        sys.exit(f"the icon of {size} pixels has {bits} bits a pixel, not 32")
    rows = []
    for y in reversed(range(size)):
        row = bytearray(bitmap[header + y * size * 4 : header + (y + 1) * size * 4])
        row[0::4], row[2::4] = row[2::4], row[0::4]
        rows.append(b"\0" + bytes(row))
    return (
        PNG
        + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 9))
        + chunk(b"IEND", b"")
    )


def main():
    icon, folder, name = Path(sys.argv[1]).read_bytes(), Path(sys.argv[2]), sys.argv[3]
    for at in range(struct.unpack_from("<H", icon, 4)[0]):
        entry = struct.unpack_from("<BBBBHHII", icon, 6 + 16 * at)
        size, length, offset = entry[0] or 256, entry[6], entry[7]
        image = icon[offset : offset + length]
        path = folder / f"{size}x{size}" / "apps" / f"{name}.png"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(image if image.startswith(PNG) else png(image, size))


main()
