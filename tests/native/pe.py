"""Data-only PE fixture for parser tests. Never run this file as an application."""
from struct import pack, pack_into


def version_info(version):
    def padded(data):
        return data + bytes(-len(data) % 4)

    def utf16(text):
        return (text + "\0").encode("utf-16le")

    def node(key, value=b"", children=(), kind=1):
        block = bytearray(padded(bytes(6) + utf16(key)) + value)
        for child in children:
            block = bytearray(padded(block) + child)
        pack_into("<HHH", block, 0, len(block), len(value) // (kind + 1), kind)
        return block

    major, minor, patch = map(int, version.split("."))
    ms, ls = major << 16 | minor, patch << 16
    fixed = pack("<13I", 0xFEEF04BD, 0x10000, ms, ls, ms, ls, 0x3F, 0, 0x40004, 1, 0, 0, 0)
    strings = node("040904b0", children=[
        node("FileVersion", utf16(version)), node("ProductVersion", utf16(version)),
    ])
    translation = node("Translation", pack("<HH", 1033, 1200), kind=0)
    return node("VS_VERSION_INFO", fixed, [
        node("StringFileInfo", children=[strings]),
        node("VarFileInfo", children=[translation]),
    ], kind=0)


def pe(version):
    # PE32+, AMD64, GUI subsystem. One resource path RT_VERSION/1/en-US.
    data = bytearray(0x600)
    data[:2] = b"MZ"
    pack_into("<I", data, 0x3C, 0x80)
    pack_into("<4sHHIIIHH", data, 0x80, b"PE\0\0", 0x8664, 2, 0, 0, 0, 240, 0x22)
    opt = 0x98
    pack_into("<H", data, opt, 0x20B)
    pack_into("<IIQII", data, opt + 16, 0x1000, 0x1000, 0x140000000, 4096, 512)
    pack_into("<II", data, opt + 56, 0x3000, 512)
    pack_into("<H", data, opt + 68, 2)
    pack_into("<I", data, opt + 108, 16)
    pack_into("<II", data, opt + 128, 0x2000, 512)
    for i, (name, flags) in enumerate([(b".text", 0x60000020), (b".rsrc", 0x40000040)]):
        pack_into("<8sIIII16xI", data, opt + 240 + 40 * i,
                  name, 512, (i + 1) * 4096, 512, (i + 1) * 512, flags)
    for i, (key, pointer) in enumerate([(16, 0x80000018), (1, 0x80000030), (1033, 72)]):
        pack_into("<HII", data, 1024 + i * 24 + 14, 1, key, pointer)
    resource = version_info(version)
    assert len(resource) <= 512 - 88
    pack_into("<II", data, 1024 + 72, 0x2000 + 88, len(resource))
    data[1024 + 88:1024 + 88 + len(resource)] = resource
    return bytes(data)
