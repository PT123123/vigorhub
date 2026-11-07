#!/usr/bin/env python3
"""核验 exe 里是否真的内嵌了图标（纯读文件解析 PE 资源目录，不调用任何系统 API）。

用法：python tools/verify_icon.py [exe 路径]
默认检查 target/debug/health-motion.exe。

排查顺序里这是第 1 步：先确认 RT_GROUP_ICON / RT_ICON 存在、条目几个，
再谈图标长什么样。运行期 API（setWindowIcon 一类）永远改不到这份构建期资源。
"""

import pathlib
import struct
import sys

RT_ICON = 3
RT_GROUP_ICON = 14


def read_pe(data):
    e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
    assert data[e_lfanew:e_lfanew + 4] == b"PE\0\0", "不是 PE 文件"
    coff = e_lfanew + 4
    nsec = struct.unpack_from("<H", data, coff + 2)[0]
    size_opt = struct.unpack_from("<H", data, coff + 16)[0]
    opt = coff + 20
    magic = struct.unpack_from("<H", data, opt)[0]
    # PE32+ 的数据目录在 optional header +112，PE32 在 +96
    dd_off = opt + (112 if magic == 0x20B else 96)
    rsrc_rva, rsrc_size = struct.unpack_from("<II", data, dd_off + 2 * 8)
    sec_off = opt + size_opt
    sections = []
    for i in range(nsec):
        o = sec_off + i * 40
        name = data[o:o + 8].rstrip(b"\0").decode("ascii", "replace")
        vsize, vaddr, rawsize, rawptr = struct.unpack_from("<IIII", data, o + 8)
        sections.append((name, vaddr, max(vsize, rawsize), rawptr))
    def rva2off(rva):
        for _, vaddr, span, rawptr in sections:
            if vaddr <= rva < vaddr + span:
                return rawptr + (rva - vaddr)
        raise ValueError(f"RVA 0x{rva:x} 不在任何节内")
    return rsrc_rva, rsrc_size, rva2off(rsrc_rva), rva2off


def directory_entries(data, base, rel):
    p = base + rel
    n_named, n_id = struct.unpack_from("<HH", data, p + 12)
    return [
        struct.unpack_from("<II", data, p + 16 + 8 * i)
        for i in range(n_named + n_id)
    ]


def icon_entries(data, base, rel, rva2off):
    """返回 RT_ICON 层每个条目的 (id, 数据字节)。"""
    out = []
    for name, off in directory_entries(data, base, rel):
        if not off & 0x80000000:
            continue
        for lang, lang_off in directory_entries(data, base, off & 0x7FFFFFFF):
            p = base + (lang_off & 0x7FFFFFFF)  # IMAGE_RESOURCE_DATA_ENTRY
            data_rva, size = struct.unpack_from("<II", data, p)
            raw = data[rva2off(data_rva):rva2off(data_rva) + size]
            out.append((name, lang, raw))
    return out


def describe(raw):
    if raw[:8] == b"\x89PNG\r\n\x1a\n":
        w, h = struct.unpack_from(">II", raw, 16)
        return f"PNG {w}x{h}"
    if len(raw) >= 40 and struct.unpack_from("<I", raw, 0)[0] == 40:
        w, h = struct.unpack_from("<ii", raw, 4)
        return f"DIB {w}x{abs(h) // 2}"
    return f"未知格式 ({len(raw)} bytes)"


def main():
    root = pathlib.Path(__file__).resolve().parents[1]
    exe = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else root / "target/debug/health-motion.exe"
    data = exe.read_bytes()
    rsrc_rva, rsrc_size, base, rva2off = read_pe(data)
    print(f"exe           : {exe}")
    print(f".rsrc         : RVA 0x{rsrc_rva:x}, size {rsrc_size} bytes")

    top = directory_entries(data, base, 0)
    types = {}
    for name, off in top:
        if name in (RT_ICON, RT_GROUP_ICON) and off & 0x80000000:
            types[name] = off & 0x7FFFFFFF

    groups = len(directory_entries(data, base, types[RT_GROUP_ICON])) if RT_GROUP_ICON in types else 0
    icons = icon_entries(data, base, types[RT_ICON], rva2off) if RT_ICON in types else []
    print(f"RT_GROUP_ICON : {groups} 组")
    print(f"RT_ICON       : {len(icons)} 幅")
    for icon_id, lang, raw in icons:
        print(f"  id={icon_id:<3} lang={lang:<5} {describe(raw)}")

    if groups and len(icons) >= 1:
        print("结论：exe 已内嵌图标资源 ✔")
        return 0
    print("结论：exe 没有图标资源（会显示 Windows 默认图标）✘")
    return 1


if __name__ == "__main__":
    sys.exit(main())
