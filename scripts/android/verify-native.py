"""Check the final APK's ABI, load-segment and 16 KiB direct-loading contracts."""
import struct
import sys
import zipfile


EXPECTED = {"arm64-v8a": (2, 183), "armeabi-v7a": (1, 40), "x86_64": (2, 62)}


def dex_classes(dex):
    # Resolve class_defs -> type_ids -> string_ids in the delivered dex.
    strings = struct.unpack_from("<I", dex, 60)[0]
    types = struct.unpack_from("<I", dex, 68)[0]
    count, classes = struct.unpack_from("<II", dex, 96)
    for index in range(count):
        type_id = struct.unpack_from("<I", dex, classes + 32 * index)[0]
        string_id = struct.unpack_from("<I", dex, types + 4 * type_id)[0]
        offset = struct.unpack_from("<I", dex, strings + 4 * string_id)[0]
        while dex[offset] & 0x80:  # Skip the ULEB128 UTF-16 length.
            offset += 1
        start = offset + 1
        yield dex[start:dex.index(0, start)]


def check_elf(contents, abi):
    elf_class, machine = EXPECTED[abi]
    if contents[:6] != b"\x7fELF" + bytes([elf_class, 1]):
        raise ValueError(f"{abi}: wrong ELF class or endianness")
    if struct.unpack_from("<HH", contents, 16) != (3, machine):
        raise ValueError(f"{abi}: wrong ELF type or machine")
    if elf_class == 2:
        start = struct.unpack_from("<Q", contents, 32)[0]
        stride, count = struct.unpack_from("<HH", contents, 54)
        segment = struct.Struct("<IIQQQQQQ")
    else:
        start = struct.unpack_from("<I", contents, 28)[0]
        stride, count = struct.unpack_from("<HH", contents, 42)
        segment = struct.Struct("<IIIIIIII")
    loads = []
    for index in range(count):
        header = segment.unpack_from(contents, start + index * stride)
        if header[0] == 1:
            loads.append(header[-1])
    if not loads or min(loads) < 16384:
        raise ValueError(f"{abi}: ELF load segments lack 16 KiB alignment")


def main(path):
    with zipfile.ZipFile(path) as apk:
        names = apk.namelist()
        if not {"AndroidManifest.xml", "classes.dex", "resources.arsc"}.issubset(names):
            raise ValueError("Incomplete APK")
        if len(set(names)) != len(names):
            raise ValueError("Duplicate APK entries")
        required = {
            b"Lio/github/weironz/mica/MicaApplication;",
            b"Lcom/longbridge/nsh/AppActivity;",
            b"Lcom/longbridge/nsh/Native;",
            b"Lorg/rustls/platformverifier/CertificateVerifier;",
        }
        for name in names:
            if name.startswith("classes") and name.endswith(".dex"):
                required.difference_update(dex_classes(apk.read(name)))
        if required:
            raise ValueError(f"Missing Android runtime classes: {sorted(required)}")
        libraries = {name for name in names if name.startswith("lib/") and name.endswith(".so")}
        primary = {f"lib/{abi}/libnsh.so" for abi in EXPECTED}
        allowed = primary | {f"lib/{abi}/libc++_shared.so" for abi in EXPECTED}
        if not primary <= libraries <= allowed:
            raise ValueError(f"Unexpected native libraries: {sorted(libraries)}")
        for name in sorted(libraries):
            info = apk.getinfo(name)
            if info.compress_type != zipfile.ZIP_STORED:
                raise ValueError(f"Native library is compressed: {name}")
            check_elf(apk.read(info), name.split("/")[1])
    print("Verified native libraries: arm64-v8a, armeabi-v7a, x86_64 (16 KiB)")


if __name__ == "__main__":
    main(sys.argv[1])
