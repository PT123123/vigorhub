#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
deploy_workshop.py —— 把 release 构建发布到 C:\\workshop\\vigorhub-<版本>。

逻辑与本机其他 Windows 应用（slidetrace / aura / flowtary / taskinformer）的
deploy_workshop 保持一致：

    0. 【构建前】justfile 先调 `--bump-only`：读 Cargo.toml 里 [package] 段的 version，
       把 patch 位 +1（如 0.1.0 -> 0.1.1）并写回，让接下来的 cargo build 带上新版本号；
    1. `--no-bump` 模式把 target\\release\\vigorhub.exe 拷进
       C:\\workshop\\vigorhub-<ver>\\vigorhub.exe；
    2. 自检「exe 内嵌的 FileVersion == 目录名版本」+「exe 比 Cargo.toml 新」+
       「exe 是 GUI 子系统（启动不弹 cmd 窗口）」，抓「压根没重新构建 / 先构建后 bump」
       这种假部署，以及「按控制台子系统链接」这种会让主界面多出黑框的构建。

这个脚本**只负责发布二进制**，不解决运行时问题：开机自启条目的路径校正、
LAN 端口被占用时的自适应，全部由 Rust 程序自己在启动时处理（见
src/autostart.rs 的 refresh_if_stale 与 src/lan.rs 的 bind_http_server）。
脚本不碰注册表、不改端口配置、不调 netsh。

为什么版本号必须在构建**之前**推进：

    版本号来自 Cargo.toml，是编译期常量（winresource 把 CARGO_PKG_VERSION 写进
    VS_FIXEDFILEINFO 的 FileVersion）。如果「先构建、再 bump、再拷贝」，那么
    vigorhub-<ver> 目录里的 exe 其实带着 <ver-1> 的号 —— 目录名与二进制对不上，
    回头根本分不清哪个目录是哪个构建。

为什么自检用 PE 版本资源、而不是像 aura 那样跑 `exe --version`：

    本程序是 GPUI 桌面应用，没有 --version 早退路径，跑起来会开窗口、抢托盘、
    起 HTTP 服务，不能拿来做只读自检。这里直接解析 PE 的 RT_VERSION 资源
    （纯读文件，不启动进程），证据同样硬。若环境缺 rc.exe 导致没有版本资源，
    只警告不阻断部署，此时靠 mtime 自检兜底。

为什么 bump 之后不能加 --locked：

    Cargo.lock 里记着根包自己的版本号（name = "vigorhub" 那一条）。改了
    Cargo.toml 的 version 而 lock 没跟着变时，cargo build --locked 会报
    「the lock file needs to be updated」。这里只动版本号、不涉及依赖解析，
    让 cargo 自己更新 lock 即可。

数据与环境分离：

    二进制放 C:\\workshop\\vigorhub-<ver>\\；用户数据仍由程序自己写在
    %LOCALAPPDATA%\\vigorhub\\state.json（见 src/store.rs）。
    两者互不影响，替换构建不会动到数据。

用法（由 justfile 的 deploy 按此顺序调用）：

    python tools/deploy_workshop.py --bump-only   # 1) 先推进版本号并写回 Cargo.toml
    cargo build --release                         # 2) 用新版本号构建
    python tools/deploy_workshop.py --no-bump     # 3) 拷贝 + 自检
    python tools/deploy_workshop.py --run-latest  # 4) 启动版本号最新的那份部署
"""
import argparse
import os
import re
import shutil
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

CARGO_TOML = os.path.join(ROOT, "Cargo.toml")
BINARY = os.path.join(ROOT, "target", "release", "vigorhub.exe")

WORKSHOP = r"C:\workshop"
APP_NAME = "vigorhub"
EXE_NAME = "vigorhub.exe"

# ---------------- 版本号读写（只动 [package] 段，且逐字节保留其余内容） ----------------

def package_version_span(text):
    """定位 [package] 段里 version 的值区间，返回 (version, start, end)。

    必须限定在 [package] 段内：Cargo.toml 的依赖项也带 version 字段，全局搜会抓错地方。
    """
    section = re.search(r"(?ms)^\[package\][ \t]*$(.*?)(?=^\[|\Z)", text)
    if not section:
        raise SystemExit("Cargo.toml 里找不到 [package] 段")

    body_start = section.start(1)
    found = re.search(r'(?m)^[ \t]*version[ \t]*=[ \t]*"([^"]+)"', section.group(1))
    if not found:
        raise SystemExit("Cargo.toml 的 [package] 段里找不到 version")

    return found.group(1), body_start + found.start(1), body_start + found.end(1)


def bump_patch(version):
    """'0.1.0' -> '0.1.1'。只接受纯 x.y.z（带预发布后缀的一律拒绝，避免瞎猜）。"""
    parts = version.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise SystemExit(f"版本号不是 x.y.z 形式，无法推进 patch：{version!r}")
    parts[2] = str(int(parts[2]) + 1)
    return ".".join(parts)


def read_file_raw(path):
    """按原样读（newline='' 关闭换行转换），避免写回时把 CRLF 变成 LF。"""
    with open(path, "r", encoding="utf-8", newline="") as fh:
        return fh.read()


def write_file_raw(path, text):
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(text)


def bump_in_file():
    """把 Cargo.toml 的 patch 位 +1 并写回，返回 (旧版本, 新版本)。"""
    text = read_file_raw(CARGO_TOML)
    base, start, end = package_version_span(text)
    new = bump_patch(base)
    write_file_raw(CARGO_TOML, text[:start] + new + text[end:])
    return base, new


# ---------------- 自检：读 exe 里的 PE 版本资源（不启动进程） ----------------

def read_pe(data):
    """返回 (资源目录 RVA, size, 文件内偏移基址, rva->file offset 函数)。"""
    e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
    assert data[e_lfanew:e_lfanew + 4] == b"PE\0\0", "不是 PE 文件"
    coff = e_lfanew + 4
    nsec = struct.unpack_from("<H", data, coff + 2)[0]
    size_opt = struct.unpack_from("<H", data, coff + 16)[0]
    opt = coff + 20
    magic = struct.unpack_from("<H", data, opt)[0]
    # PE32+ 的数据目录在 optional header +112，PE32 在 +96；资源目录是第 3 项
    dd_off = opt + (112 if magic == 0x20B else 96)
    rsrc_rva, rsrc_size = struct.unpack_from("<II", data, dd_off + 2 * 8)
    sec_off = opt + size_opt
    sections = []
    for i in range(nsec):
        o = sec_off + i * 40
        vsize, vaddr, rawsize, rawptr = struct.unpack_from("<IIII", data, o + 8)
        sections.append((vaddr, max(vsize, rawsize), rawptr))

    def rva2off(rva):
        for vaddr, span, rawptr in sections:
            if vaddr <= rva < vaddr + span:
                return rawptr + (rva - vaddr)
        raise ValueError(f"RVA 0x{rva:x} 不在任何节内")

    return rsrc_rva, rsrc_size, rva2off(rsrc_rva), rva2off


def directory_entries(data, base, rel):
    p = base + rel
    n_named, n_id = struct.unpack_from("<HH", data, p + 12)
    return [struct.unpack_from("<II", data, p + 16 + 8 * i)
            for i in range(n_named + n_id)]


def exe_file_version(exe_path):
    """解析 RT_VERSION 的 VS_FIXEDFILEINFO.dwFileVersion*，返回 'x.y.z' 或 None。

    winresource 会把 Cargo.toml 的 package.version 写进 FileVersion / ProductVersion，
    FIXEDFILEINFO 里则是 (major<<16|minor, patch<<16|build)。没找到版本资源时返回 None
    （常见于机器缺 rc.exe，build.rs 会打印 warning 跳过资源编译）。
    """
    RT_VERSION = 16
    VS_FFI_SIGNATURE = struct.pack("<I", 0xFEEF04BD)
    try:
        with open(exe_path, "rb") as fh:
            data = fh.read()
        _, _, base, rva2off = read_pe(data)
        for name, off in directory_entries(data, base, 0):
            if name != RT_VERSION or not off & 0x80000000:
                continue
            for _id, id_off in directory_entries(data, base, off & 0x7FFFFFFF):
                if not id_off & 0x80000000:
                    continue
                for _lang, lang_off in directory_entries(data, base, id_off & 0x7FFFFFFF):
                    p = base + (lang_off & 0x7FFFFFFF)  # IMAGE_RESOURCE_DATA_ENTRY
                    data_rva, size = struct.unpack_from("<II", data, p)
                    raw = data[rva2off(data_rva):rva2off(data_rva) + size]
                    at = raw.find(VS_FFI_SIGNATURE)
                    if at < 0 or at + 16 > len(raw):
                        continue
                    ms, ls = struct.unpack_from("<II", raw, at + 8)
                    return f"{ms >> 16}.{ms & 0xFFFF}.{ls >> 16}"
    except Exception:
        return None
    return None


# PE Optional Header 里的 Subsystem 取值。
IMAGE_SUBSYSTEM_WINDOWS_GUI = 2  # Windows GUI：不分配控制台，启动没有黑框窗口
IMAGE_SUBSYSTEM_WINDOWS_CUI = 3  # Windows 控制台：启动会弹出一个 cmd 窗口


def exe_subsystem(exe_path):
    """读 PE Optional Header 的 Subsystem 字段，返回 2(GUI) / 3(CUI) 或 None。

    纯读文件、不启动进程。Subsystem 在 Optional Header 里的偏移：PE32+ 是 68，
    PE32 是 72（PE32 多一个 BaseOfData 字段，其后全部后移 4 字节）。

    这条自检盯的是「启动主界面会不会弹 cmd 窗口」：Rust 默认按控制台子系统链接，
    双击 / 开机自启 / 托盘重启都会多出一个黑框。只有 GUI 子系统（2）才对。
    """
    try:
        with open(exe_path, "rb") as fh:
            data = fh.read()
        e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
        if data[e_lfanew:e_lfanew + 4] != b"PE\0\0":
            return None
        coff = e_lfanew + 4
        magic = struct.unpack_from("<H", data, coff + 20)[0]
        off = coff + 20 + (68 if magic == 0x20B else 72)
        return struct.unpack_from("<H", data, off)[0]
    except Exception:
        return None


def running_instances():
    """正在运行的 vigorhub.exe / 更名前 health-motion.exe 的 pid 列表（只读探测）。

    对 tasklist 的原始字节做匹配：中文系统上 tasklist 输出是 GBK，text=True 会按
    UTF-8 解码并抛 UnicodeDecodeError。要提取的 `"vigorhub.exe","1234"` 是纯 ASCII。
    探测失败一律返回空表 —— 它只是个提示，不该让整个部署报错。
    """
    pids = []
    # 更名前留下的旧构建也列出来：新进程启动时的 src/instance.rs 会请它优雅退出。
    for name in (EXE_NAME, "health-motion.exe"):
        try:
            proc = subprocess.run(
                ["tasklist", "/FI", "IMAGENAME eq " + name, "/FO", "CSV", "/NH"],
                capture_output=True, timeout=20,
            )
            pids.extend(
                int(pid)
                for pid in re.findall(
                    rb'"' + re.escape(name.encode("ascii")) + rb'","(\d+)"',
                    proc.stdout,
                )
            )
        except Exception:
            continue
    return sorted(set(pids))


# ---------------- 启动最近一次部署 ----------------

def run_latest():
    """启动 C:\\workshop 下版本号最大的 vigorhub-<ver>\\vigorhub.exe。

    按版本数值排序而不是目录名字典序，否则 0.1.10 会排在 0.1.9 前面。
    用 DETACHED_PROCESS 让 GUI 进程脱离 shell，避免 just 一直等着不返回。
    旧版本实例不用在这里关：新进程启动时的 src/instance.rs 会投递 WM_CLOSE
    请求它走正常退出链路并等待完成。
    """
    if not os.path.isdir(WORKSHOP):
        raise SystemExit(f"{WORKSHOP} 不存在 —— 请先执行 just deploy")

    candidates = []
    for name in os.listdir(WORKSHOP):
        if not name.startswith(APP_NAME + "-"):
            continue
        raw = name[len(APP_NAME) + 1:]
        parts = raw.split(".")
        if len(parts) != 3 or not all(p.isdigit() for p in parts):
            continue
        exe = os.path.join(WORKSHOP, name, EXE_NAME)
        if os.path.isfile(exe):
            candidates.append((tuple(map(int, parts)), name, exe))

    if not candidates:
        raise SystemExit(f"{WORKSHOP} 下没有可用的 {APP_NAME}-<版本>\\{EXE_NAME}")

    _, name, exe = max(candidates, key=lambda c: c[0])
    flags = 0
    if hasattr(subprocess, "DETACHED_PROCESS"):
        flags = subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP
    proc = subprocess.Popen([exe], cwd=os.path.dirname(exe), creationflags=flags,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, close_fds=True)
    print(f"[run] 已启动 {name}：{exe} (pid {proc.pid})")


# ---------------- 主流程 ----------------

def main() -> None:
    ap = argparse.ArgumentParser(
        description="把 vigorhub 的 release 构建发布到 C:\\workshop\\vigorhub-<版本>")
    ap.add_argument("--bump-only", action="store_true",
                    help="只把 Cargo.toml 的 patch +1 并写回（构建前调用），不做拷贝")
    ap.add_argument("--no-bump", action="store_true",
                    help="按 Cargo.toml 当前版本部署、不再 +1（版本号已由 --bump-only 推进）")
    ap.add_argument("--run-latest", action="store_true",
                    help="不构建、不部署，直接启动 C:\\workshop 下版本号最新的那份")
    args = ap.parse_args()

    if sum((args.bump_only, args.no_bump, args.run_latest)) > 1:
        raise SystemExit("--bump-only / --no-bump / --run-latest 只能单独使用")

    if args.run_latest:
        run_latest()
        return

    if args.bump_only:
        base, new = bump_in_file()
        print(f"[ver] 构建前先推进版本号：{base} -> {new}")
        return

    version, _, _ = package_version_span(read_file_raw(CARGO_TOML))
    if args.no_bump:
        print(f"[ver] 版本号: {version}（已由 --bump-only 提前推进，本次不再 +1）")
    else:
        base, version = bump_in_file()
        print(f"[ver] 版本号: {base} -> {version}（已写回 Cargo.toml）")

    if not os.path.isfile(BINARY):
        raise SystemExit(f"构建产物不存在：{BINARY}\n请先执行 cargo build --release")

    pids = running_instances()
    if pids:
        print(f"[info] 检测到正在运行的 {EXE_NAME}（pid: {', '.join(map(str, pids))}）。"
              f"它跑的是旧目录那份；新版启动时会自动请求旧实例优雅退出，无需先从托盘退出。")

    target = os.path.join(WORKSHOP, f"{APP_NAME}-{version}")
    os.makedirs(target, exist_ok=True)
    dest_exe = os.path.join(target, EXE_NAME)
    # 不做 rmtree：版本化目录里可能还放着用户的东西，只覆盖 exe 本身。
    shutil.copy2(BINARY, dest_exe)

    print("[done] deploy 完成:")
    print(f"  {dest_exe}")

    # 自检 1：构建产物必须比 Cargo.toml 新（防止「根本没重新构建」就照旧拷贝）
    if os.path.getmtime(BINARY) < os.path.getmtime(CARGO_TOML):
        print(f"[warn] target\\release\\{EXE_NAME} 比 Cargo.toml 还旧 —— 这次很可能没有真正重建。")
        print("       先跑 cargo build --release，再执行 deploy。")
        sys.exit(1)

    # 自检 2：目录名必须等于 exe 内嵌的 FileVersion
    embedded = exe_file_version(dest_exe)
    if embedded is None:
        print("[warn] exe 里没有 RT_VERSION 版本资源（可能缺 rc.exe），跳过版本核对；"
              "请留意 build.rs 的 warning。")
    elif embedded != version:
        print(f"[warn] 目录名是 {version}，exe 内嵌 FileVersion 却是 {embedded} ——")
        print("       大概率是「先构建后 bump」留下的旧产物，回头分不清哪个目录是哪个构建。")
        sys.exit(1)
    else:
        print(f"[check] exe 内嵌 FileVersion = {embedded}，与目录名一致 ✔")

    # 自检 3：exe 必须是 GUI 子系统。主程序是桌面应用，若按控制台子系统链接，
    # 双击 / 开机自启 / 托盘重启都会在桌面上弹出一个黑框 cmd 窗口。
    subsystem = exe_subsystem(dest_exe)
    if subsystem is None:
        print("[warn] 读不出 exe 的 PE 子系统信息，跳过子系统核对。")
    elif subsystem == IMAGE_SUBSYSTEM_WINDOWS_GUI:
        print("[check] exe 子系统 = Windows GUI（启动不弹控制台窗口）✔")
    else:
        print(f"[error] exe 子系统是 {subsystem}（{IMAGE_SUBSYSTEM_WINDOWS_CUI} = 控制台，"
              f"{IMAGE_SUBSYSTEM_WINDOWS_GUI} = GUI），启动主界面会弹出 cmd 窗口。")
        print("       请检查 src/main.rs 顶部的 #![cfg_attr(windows, windows_subsystem = \"windows\")]。")
        sys.exit(1)

    # 开机自启路径校正由程序启动时自己完成（src/autostart.rs::refresh_if_stale），
    # 这个脚本不碰注册表。


if __name__ == "__main__":
    main()
