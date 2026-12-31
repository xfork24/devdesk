"""Pictures the production cluster accepts: it recognizes the content itself."""

import struct
import zlib


def picture(note=b""):
    """A white PNG of 8 by 8 points. Different notes make different files."""

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", 8, 8, 8, 0, 0, 0, 0)
    rows = zlib.compress((b"\0" + b"\xff" * 8) * 8)
    parts = [chunk(b"IHDR", head), chunk(b"noTe", note), chunk(b"IDAT", rows), chunk(b"IEND", b"")]
    return b"\x89PNG\r\n\x1a\n" + b"".join(parts)
