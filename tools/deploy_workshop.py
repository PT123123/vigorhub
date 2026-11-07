#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
deploy_workshop.py —— 把 release 构建发布到 C:\\workshop\\health-motion-<版本>。

逻辑与本机其他 Windows 应用（slidetrace / aura / flowtary / taskinformer）的
deploy_workshop 保持一致：

    0. 【构建前】justfile 先调 `--bump-only`：读 Cargo.toml 里 [package] 段的 version，
       把 patch 位 +1（如 0.1.0 -> 0.1.1）并写回，让接下来的 cargo build 带上新版本号；
    1. `--no-bump` 模式把 target\\release\\health-motion.exe 拷进
       C:\\workshop\\health-motion-<ver>\\health-motion.exe；
    2. 自检「exe 内嵌的 FileVersion == 目录名版本」+「exe 比 Cargo.toml 新」，
       抓「压根没重新构建 / 先构建后 bump」这种假部署；
    3. 若开机自启已开启且指向旧 workshop 构建，把注册表 Run 键重指到新 exe。

为什么版本号必须在构建**之前**推进：

    版本号来自 Cargo.toml，是编译期常量（winresource 把 CARGO_PKG_VERSION 写进
    VS_FIXEDFILEINFO 的 FileVersion）。如果「先构建、再 bump、再拷贝」，那么
    health-motion-<ver> 目录里的 exe 其实带着 <ver-1> 的号 —— 目录名与二进制对不上，
    回头根本分不清哪个目录是哪个构建。

为什么自检用 PE 版本资源、而不是像 aura 那样跑 `exe --version`：

    本程序是 GPUI 桌面应用，没有 --version 早退路径，跑起来会开窗口、抢托盘、
    起 HTTP 服务，不能拿来做只读自检。这里直接解析 PE 的 RT_VERSION 资源
    （纯读文件，不启动进程），证据同样硬。若环境缺 rc.exe 导致没有版本资源，
    只警告不阻断部署，此时靠 mtime 自检兜底。

为什么 bump 之后不能加 --locked：

    Cargo.lock 里记着根包自己的版本号（name = "health-motion" 那一条）。改了
    Cargo.toml 的 version 而 lock 没跟着变时，cargo build --locked 会报
    「the lock file needs to be updated」。这里只动版本号、不涉及依赖解析，
    让 cargo 自己更新 lock 即可。

数据与环境分离：

    二进制放 C:\\workshop\\health-motion-<ver>\\；用户数据仍由程序自己写在
    %LOCALAPPDATA%\\health-motion\\state.json（见 src/store.rs）。
    两者互不影响，替换构建不会动到数据。

用法（由 justfile 的 deploy-workshop 按此顺序调用）：

    python tools/deploy_workshop.py --bump-only   # 1) 先推进版本号并写回 Cargo.toml
    cargo build --release                         # 2) 用新版本号构建
    python tools/deploy_workshop.py --no-bump     # 3) 拷贝 + 自检 + 重指自启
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
BINARY = os.path.join(ROOT, "target", "release", "health-motion.exe")

WORKSHOP = r"C:\workshop"
APP_NAME = "health-motion"
EXE_NAME = "health-motion.exe"

RUN_PATH = r"Software\Microsoft\Windows\CurrentVersion\Run"
RUN_VALUE = "health-motion"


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


def running_instances():
    """正在运行的 health-motion.exe 的 pid 列表（只读探测，不打扰目标进程）。

    对 tasklist 的原始字节做匹配：中文系统上 tasklist 输出是 GBK，text=True 会按
    UTF-8 解码并抛 UnicodeDecodeError。要提取的 `"health-motion.exe","1234"` 是纯 ASCII。
    探测失败一律返回空表 —— 它只是个提示，不该让整个部署报错。
    """
    try:
        proc = subprocess.run(
            ["tasklist", "/FI", "IMAGENAME eq " + EXE_NAME, "/FO", "CSV", "/NH"],
            capture_output=True, timeout=20,
        )
        return sorted(
            int(pid)
            for pid in re.findall(
                rb'"' + re.escape(EXE_NAME.encode("ascii")) + rb'","(\d+)"',
                proc.stdout,
            )
        )
    except Exception:
        return []


# ---------------- 开机自启重指 ----------------

def refresh_autostart(dest_exe):
    """若开机自启已开启且指向旧 workshop 构建，把 Run 键重指到本次部署的 exe。

    版本化目录每次部署都会换路径，不重指的话开机启动的永远是旧目录那份。
    只在「键已存在、且值指向 C:\\workshop 下的 health-motion.exe」时才写，
    不主动开启自启，也不碰用户自定义的其它路径。
    """
    try:
        import winreg
    except ImportError:
        return  # 非 Windows

    try:
        key = winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_PATH, 0,
                             winreg.KEY_READ | winreg.KEY_SET_VALUE)
    except OSError:
        return  # Run 键不存在（未开启自启），什么都不做

    with key:
        try:
            old, _ = winreg.QueryValueEx(key, RUN_VALUE)
        except FileNotFoundError:
            return
        old_path = old.strip().strip('"')
        if not old_path.lower().endswith("health-motion.exe"):
            return
        if not old_path.lower().startswith(WORKSHOP.lower() + "\\"):
            return  # 指向开发目录等自定义路径，交给用户自己决定
        if os.path.normcase(os.path.abspath(old_path)) == os.path.normcase(os.path.abspath(dest_exe)):
            return
        new = f'"{dest_exe}"'
        winreg.SetValueEx(key, RUN_VALUE, 0, winreg.REG_SZ, new)
        print(f"[autostart] 开机自启已重指：{old_path} -> {dest_exe}")


# ---------------- 启动最近一次部署 ----------------

def run_latest():
    """启动 C:\\workshop 下版本号最大的 health-motion-<ver>\\health-motion.exe。

    按版本数值排序而不是目录名字典序，否则 0.1.10 会排在 0.1.9 前面。
    用 DETACHED_PROCESS 让 GUI 进程脱离 shell，避免 just 一直等着不返回。
    """
    if not os.path.isdir(WORKSHOP):
        raise SystemExit(f"{WORKSHOP} 不存在 —— 请先执行 just deploy-workshop")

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
        description="把 health-motion 的 release 构建发布到 C:\\workshop\\health-motion-<版本>")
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
        print(f"[warn] 检测到正在运行的 {EXE_NAME}（pid: {', '.join(map(str, pids))}）。"
              f"它跑的是旧目录那份；如需切到新版，请先从托盘退出再启动。")

    target = os.path.join(WORKSHOP, f"{APP_NAME}-{version}")
    os.makedirs(target, exist_ok=True)
    dest_exe = os.path.join(target, EXE_NAME)
    # 不做 rmtree：版本化目录里可能还放着用户的东西，只覆盖 exe 本身。
    shutil.copy2(BINARY, dest_exe)

    print("[done] deploy-workshop 完成:")
    print(f"  {dest_exe}")

    # 自检 1：构建产物必须比 Cargo.toml 新（防止「根本没重新构建」就照旧拷贝）
    if os.path.getmtime(BINARY) < os.path.getmtime(CARGO_TOML):
        print(f"[warn] target\\release\\{EXE_NAME} 比 Cargo.toml 还旧 —— 这次很可能没有真正重建。")
        print("       先跑 cargo build --release，再执行 deploy-workshop。")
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

    refresh_autostart(dest_exe)


if __name__ == "__main__":
    main()
