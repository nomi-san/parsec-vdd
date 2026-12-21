"""End a setup's version strings at their text, in place.

    python setup/trim-version-strings.py SETUP.EXE

Inno Setup writes each of the setup's version strings over a placeholder of
spaces and leaves the rest of the spaces after the text: the product name reads
"ParsecDisplay" and 47 spaces. SignPath compares the product name and version
with the artifact configuration's as they are, so it refuses the setup. This
turns those trailing spaces into NULs, where Windows ends a string anyway.
Nothing moves and the file keeps its size; Inno's loader checks its offset
table, its size and its setup data, not the version resource.
"""
import struct
import sys

RT_VERSION = 16
SUBDIRECTORY = 0x80000000
OFFSET = 0x7FFFFFFF


def version_resource(data):
    """The file offset and size of the first version resource."""
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe : pe + 4] != b"PE\0\0":
        sys.exit("Not a PE file.")
    (sections,) = struct.unpack_from("<H", data, pe + 6)
    (optional_size,) = struct.unpack_from("<H", data, pe + 20)
    optional = pe + 24
    (magic,) = struct.unpack_from("<H", data, optional)
    directories = optional + {0x10B: 96, 0x20B: 112}[magic]
    (resources,) = struct.unpack_from("<I", data, directories + 2 * 8)
    table = optional + optional_size

    def offset(rva):
        for i in range(sections):
            size, address, raw_size, raw = struct.unpack_from("<4I", data, table + i * 40 + 8)
            if address <= rva < address + max(size, raw_size):
                return rva - address + raw
        sys.exit(f"RVA {rva:#x} is in no section.")

    root = offset(resources)

    # A directory's entry: by its ID, or the first one.
    def entry(directory, wanted=None):
        named, ids = struct.unpack_from("<2H", data, directory + 12)
        for i in range(named + ids):
            name, target = struct.unpack_from("<2I", data, directory + 16 + i * 8)
            if wanted is None or name == wanted:
                return target
        sys.exit("No version resource.")

    names = entry(root, RT_VERSION)
    languages = entry(root + (names & OFFSET))
    leaf = entry(root + (languages & OFFSET))
    if not (names & SUBDIRECTORY and languages & SUBDIRECTORY) or leaf & SUBDIRECTORY:
        sys.exit("Unexpected resource directory.")
    rva, size = struct.unpack_from("<2I", data, root + leaf)
    return offset(rva), size


def blocks(data, pos, end, base):
    """Each block from pos to end: its start, its length, its key and where its value starts."""
    while pos + 6 <= end:
        (length,) = struct.unpack_from("<H", data, pos)
        if length < 6:
            return
        key_end = pos + 6
        while data[key_end : key_end + 2] != b"\0\0":
            key_end += 2
        key = data[pos + 6 : key_end].decode("utf-16-le")
        yield pos, length, key, align(key_end + 2, base)
        pos = align(pos + length, base)


# Blocks start on 32-bit boundaries, counted from the resource's start.
def align(pos, base):
    return base + (pos - base + 3) // 4 * 4


def main():
    path = sys.argv[1]
    with open(path, "rb") as file:
        data = bytearray(file.read())
    start, size = version_resource(data)
    _, length, key, value = next(blocks(data, start, start + size, start))
    if key != "VS_VERSION_INFO":
        sys.exit(f"Unexpected version resource: {key}")
    (fixed_size,) = struct.unpack_from("<H", data, start + 2)
    children = align(value + fixed_size, start)
    changed = 0
    for info, info_length, info_key, tables in blocks(data, children, start + length, start):
        if info_key != "StringFileInfo":
            continue
        for table, table_length, _, strings in blocks(data, tables, info + info_length, start):
            for string, string_length, name, text_start in blocks(data, strings, table + table_length, start):
                text_end = text_start
                while text_end < string + string_length and data[text_end : text_end + 2] != b"\0\0":
                    text_end += 2
                text = data[text_start:text_end].decode("utf-16-le")
                kept = text.rstrip(" ")
                if kept != text:
                    data[text_start + 2 * len(kept) : text_end] = bytes(text_end - text_start - 2 * len(kept))
                    changed += 1
                print(f"{name}: {kept}")
    if changed:
        with open(path, "wb") as file:
            file.write(data)
    print(f"{changed} strings ended at their text.")


if __name__ == "__main__":
    main()
