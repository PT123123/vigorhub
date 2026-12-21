<#
.SYNOPSIS
    把 release 构建发布到 C:\workshop\vigorhub-<版本>。

.DESCRIPTION
    逻辑与本机其他 Windows 应用（slidetrace / aura / flowtary / taskinformer）的
    deploy_workshop 保持一致：

        0. 【构建前】justfile 先调 -BumpOnly：读 Cargo.toml 里 [package] 段的 version，
           把 patch 位 +1（如 0.1.0 -> 0.1.1）并写回，让接下来的 cargo build 带上新版本号；
        1. -NoBump 模式把 target\release\vigorhub.exe 拷进
           C:\workshop\vigorhub-<ver>\vigorhub.exe；
        2. 自检「exe 内嵌的 FileVersion == 目录名版本」+「exe 比 Cargo.toml 新」
           +「exe 是 GUI 子系统（启动不弹 cmd 窗口）」，
           抓「压根没重新构建 / 先构建后 bump」以及「按控制台子系统链接」这两种问题。

    这个脚本**只负责发布二进制**，不解决运行时问题：开机自启条目的路径校正、
    LAN 端口被占用时的自适应，全部由 Rust 程序自己在启动时处理（见
    src/autostart.rs 的 refresh_if_stale 与 src/lan.rs 的 bind_http_server）。
    脚本不碰注册表、不改端口配置、不调 netsh。

    为什么版本号必须在构建**之前**推进：

        版本号来自 Cargo.toml，是编译期常量（winresource 会写进 VS_FIXEDFILEINFO 的
        FileVersion）。如果「先构建、再 bump、再拷贝」，那么 vigorhub-<ver> 目录里的
        exe 其实带着 <ver-1> 的号 —— 目录名与二进制对不上，回头根本分不清哪个目录
        是哪个构建。

    为什么自检用 PE 版本资源、而不是跑 `exe --version`：

        本程序是 GPUI 桌面应用，没有 --version 早退路径，跑起来会开窗口、抢托盘、
        起 HTTP 服务，不能拿来做只读自检。这里直接解析 PE 的 RT_VERSION 资源
        （纯读文件，不启动进程），证据同样硬。

    数据与环境分离：

        二进制放 C:\workshop\vigorhub-<ver>\；用户数据仍由程序自己写在
        %LOCALAPPDATA%\vigorhub\state.json（见 src/store.rs）。两者互不影响，
        替换构建不会动到数据。

.PARAMETER BumpOnly
    只把 Cargo.toml 的 patch +1 并写回（构建前调用），不做拷贝。

.PARAMETER NoBump
    按 Cargo.toml 当前版本部署、不再 +1（版本号已由 -BumpOnly 提前推进）。

.PARAMETER RunLatest
    不构建、不部署，直接启动 C:\workshop 下版本号最新的那份。

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File tools/deploy_workshop.ps1 -BumpOnly
    cargo build --release
    powershell -NoProfile -ExecutionPolicy Bypass -File tools/deploy_workshop.ps1 -NoBump
    powershell -NoProfile -ExecutionPolicy Bypass -File tools/deploy_workshop.ps1 -RunLatest
#>
param(
    [switch]$BumpOnly,
    [switch]$NoBump,
    [switch]$RunLatest
)

$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $Root "Cargo.toml"
$Binary = Join-Path $Root "target\release\vigorhub.exe"

# 桌面组件是独立仓库 GlassDeck（Win11 桌面组件框架）：与主程序并排部署，
# 由主程序按需拉起/回收（见 src/widget_host.rs）。产物路径在 vigorhub 同级
# 目录 ..\glassdeck\target\release\glassdeck.exe。
$WidgetBinary = Join-Path (Split-Path -Parent $Root) "glassdeck\target\release\glassdeck.exe"
$WidgetExeName = "glassdeck.exe"

$Workshop = "C:\workshop"
$AppName = "vigorhub"
$ExeName = "vigorhub.exe"

# PE Optional Header 里的 Subsystem 取值。
$ImageSubsystemWindowsGui = 2  # Windows GUI：不分配控制台，启动没有黑框窗口
$ImageSubsystemWindowsCui = 3  # Windows 控制台：启动会弹出一个 cmd 窗口

# 资源目录里的偏移：高位是「指向子目录」标志，掩码后才是真正的相对偏移。
$flagSubDir = [uint64]2147483648
$maskOffset = [uint64]2147483647

# ---------------- 版本号读写（只动 [package] 段，且逐字节保留其余内容） ----------------

function Get-PackageVersionSpan([string]$text) {
    <#
        定位 [package] 段里 version 的值区间，返回 @{ Version; Start; End }。

        必须限定在 [package] 段内：Cargo.toml 的依赖项也带 version 字段，全局搜会抓错地方。
    #>
    # 兼容 CRLF：`[ \t]*$` 在 .NET 多行模式下不会吞掉 `\r`，Windows 检出的
    # Cargo.toml 会因此匹配失败。显式吃掉 `\r?\n` 再进 body。
    $section = [regex]::Match($text, '(?ms)^\[package\][ \t]*\r?\n(.*?)(?=^\[|\z)')
    if (-not $section.Success) { throw "Cargo.toml 里找不到 [package] 段" }

    $body = $section.Groups[1].Value
    $bodyStart = $section.Groups[1].Index
    $found = [regex]::Match($body, '(?m)^[ \t]*version[ \t]*=[ \t]*"([^"]+)"')
    if (-not $found.Success) { throw "Cargo.toml 的 [package] 段里找不到 version" }

    $start = $bodyStart + $found.Groups[1].Index
    return @{
        Version = $found.Groups[1].Value
        Start   = $start
        End     = $start + $found.Groups[1].Length
    }
}

function Bump-Patch([string]$version) {
    <#
        '0.1.0' -> '0.1.1'。只接受纯 x.y.z（带预发布后缀的一律拒绝，避免瞎猜）。
    #>
    $parts = $version.Split('.')
    if ($parts.Count -ne 3) { throw "版本号不是 x.y.z 形式，无法推进 patch：$version" }
    foreach ($p in $parts) {
        if ($p -notmatch '^\d+$') { throw "版本号不是 x.y.z 形式，无法推进 patch：$version" }
    }
    $parts[2] = ([int]$parts[2] + 1).ToString()
    return ($parts -join '.')
}

function Read-TextRaw([string]$path) {
    # 按原样读（不转换换行），避免把 CRLF 变成 LF。
    return [System.IO.File]::ReadAllText($path, [System.Text.Encoding]::UTF8)
}

function Write-TextRaw([string]$path, [string]$text) {
    # UTF-8 无 BOM，且原样写回（换行符不变）。
    [System.IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding($false)))
}

function Invoke-Bump {
    # 把 Cargo.toml 的 patch 位 +1 并写回，返回 @{ Old; New }。
    $text = Read-TextRaw $CargoToml
    $span = Get-PackageVersionSpan $text
    $new = Bump-Patch $span.Version
    Write-TextRaw $CargoToml ($text.Substring(0, $span.Start) + $new + $text.Substring($span.End))
    return @{ Old = $span.Version; New = $new }
}

# ---------------- 自检：读 exe 里的 PE 结构（不启动进程） ----------------

function Read-PeInfo([byte[]]$data) {
    <#
        返回 @{ ResourceRva; ResourceSize; Sections }。
        Sections 每项是 @(vaddr, span, rawptr)。
    #>
    $eLfanew = [int][BitConverter]::ToUInt32($data, 0x3C)
    if ($data[$eLfanew] -ne 0x50 -or $data[$eLfanew + 1] -ne 0x45 -or
        $data[$eLfanew + 2] -ne 0 -or $data[$eLfanew + 3] -ne 0) {
        throw "不是 PE 文件"
    }
    $coff = $eLfanew + 4
    $nsec = [BitConverter]::ToUInt16($data, $coff + 2)
    $sizeOpt = [BitConverter]::ToUInt16($data, $coff + 16)
    $opt = $coff + 20
    $magic = [BitConverter]::ToUInt16($data, $opt)
    # PE32+ 的数据目录在 optional header +112，PE32 在 +96
    $ddOff = $opt + $(if ($magic -eq 0x20B) { 112 } else { 96 })
    $resourceRva = [BitConverter]::ToUInt32($data, $ddOff + 16)
    $resourceSize = [BitConverter]::ToUInt32($data, $ddOff + 20)

    $secOff = $opt + $sizeOpt
    $sections = @()
    for ($i = 0; $i -lt $nsec; $i++) {
        $o = $secOff + $i * 40
        $vsize = [uint64][BitConverter]::ToUInt32($data, $o + 8)
        $vaddr = [uint64][BitConverter]::ToUInt32($data, $o + 12)
        $rawsize = [uint64][BitConverter]::ToUInt32($data, $o + 16)
        $rawptr = [uint64][BitConverter]::ToUInt32($data, $o + 20)
        $span = if ($vsize -gt $rawsize) { $vsize } else { $rawsize }
        $sections += , @($vaddr, $span, $rawptr)
    }
    return @{
        ResourceRva  = [uint64]$resourceRva
        ResourceSize = [uint64]$resourceSize
        Sections     = $sections
    }
}

function Convert-RvaToOffset($pe, [uint64]$rva) {
    foreach ($s in $pe.Sections) {
        if ($rva -ge $s[0] -and $rva -lt ($s[0] + $s[1])) {
            return [int]($s[2] + ($rva - $s[0]))
        }
    }
    throw ("RVA 0x{0:x} 不在任何节内" -f $rva)
}

function Get-ResourceEntries([byte[]]$data, [int]$base, [int]$rel) {
    <#
        资源目录的一层条目。用具名对象而不是数组：PowerShell 返回数组时会摊平，
        调用方再按 [0]/[1] 下标取就会取错。
    #>
    $p = $base + $rel
    $nNamed = [BitConverter]::ToUInt16($data, $p + 12)
    $nId = [BitConverter]::ToUInt16($data, $p + 14)
    $out = @()
    for ($i = 0; $i -lt ($nNamed + $nId); $i++) {
        $o = $p + 16 + 8 * $i
        $out += [pscustomobject]@{
            Id     = [int][BitConverter]::ToUInt32($data, $o)
            Offset = [uint64][BitConverter]::ToUInt32($data, $o + 4)
        }
    }
    return $out
}

function Get-ExeFileVersion([string]$path) {
    <#
        解析 RT_VERSION 的 VS_FIXEDFILEINFO.dwFileVersion*，返回 'x.y.z' 或 $null。

        winresource 会把 Cargo.toml 的 package.version 写进 FileVersion / ProductVersion，
        FIXEDFILEINFO 里则是 (major<<16|minor, patch<<16|build)。没找到版本资源时返回 $null
        （常见于机器缺 rc.exe，build.rs 会打印 warning 跳过资源编译）。
    #>
    $rtVersion = 16
    $signature = [byte[]](0xBD, 0x04, 0xEF, 0xFE)   # 0xFEEF04BD，小端存放在文件里
    try {
        $data = [System.IO.File]::ReadAllBytes($path)
        $pe = Read-PeInfo $data
        $base = Convert-RvaToOffset $pe $pe.ResourceRva
        foreach ($top in (Get-ResourceEntries $data $base 0)) {
            if ($top.Id -ne $rtVersion) { continue }
            if (($top.Offset -band $flagSubDir) -eq 0) { continue }
            foreach ($id in (Get-ResourceEntries $data $base ([int]($top.Offset -band $maskOffset)))) {
                if (($id.Offset -band $flagSubDir) -eq 0) { continue }
                foreach ($lang in (Get-ResourceEntries $data $base ([int]($id.Offset -band $maskOffset)))) {
                    # IMAGE_RESOURCE_DATA_ENTRY
                    $p = $base + [int]($lang.Offset -band $maskOffset)
                    $dataRva = [uint64][BitConverter]::ToUInt32($data, $p)
                    $size = [int][BitConverter]::ToUInt32($data, $p + 4)
                    $off = Convert-RvaToOffset $pe $dataRva
                    $raw = $data[$off..($off + $size - 1)]
                    $at = -1
                    for ($k = 0; $k -le $raw.Length - 16; $k++) {
                        if ($raw[$k] -eq $signature[0] -and $raw[$k + 1] -eq $signature[1] -and
                            $raw[$k + 2] -eq $signature[2] -and $raw[$k + 3] -eq $signature[3]) {
                            $at = $k
                            break
                        }
                    }
                    if ($at -lt 0) { continue }
                    $ms = [BitConverter]::ToUInt32($raw, $at + 8)
                    $ls = [BitConverter]::ToUInt32($raw, $at + 12)
                    return ("{0}.{1}.{2}" -f ($ms -shr 16), ($ms -band 0xFFFF), ($ls -shr 16))
                }
            }
        }
    } catch {
        return $null
    }
    return $null
}

function Get-ExeSubsystem([string]$path) {
    <#
        读 PE Optional Header 的 Subsystem 字段，返回 2(GUI) / 3(CUI) 或 $null。

        纯读文件、不启动进程。Subsystem 在 Optional Header 里的偏移：PE32+ 是 68，
        PE32 是 72（PE32 多一个 BaseOfData 字段，其后全部后移 4 字节）。

        这条自检盯的是「启动主界面会不会弹 cmd 窗口」：Rust 默认按控制台子系统链接，
        双击 / 开机自启 / 托盘重启都会多出一个黑框。只有 GUI 子系统（2）才对。
    #>
    try {
        $data = [System.IO.File]::ReadAllBytes($path)
        $eLfanew = [int][BitConverter]::ToUInt32($data, 0x3C)
        $coff = $eLfanew + 4
        $magic = [BitConverter]::ToUInt16($data, $coff + 20)
        $off = $coff + 20 + $(if ($magic -eq 0x20B) { 68 } else { 72 })
        return [int][BitConverter]::ToUInt16($data, $off)
    } catch {
        return $null
    }
}

function Get-RunningInstances {
    <#
        正在运行的 vigorhub.exe / 更名前 health-motion.exe 的 pid 列表（只读探测）。

        探测失败一律返回空表 —— 它只是个提示，不该让整个部署报错。
    #>
    $pids = @()
    foreach ($name in @($ExeName, "health-motion.exe")) {
        try {
            $procs = @(Get-CimInstance -ClassName Win32_Process -Filter "Name='$name'" -ErrorAction Stop)
            foreach ($p in $procs) { $pids += [int]$p.ProcessId }
        } catch {
            continue
        }
    }
    return @($pids | Sort-Object -Unique)
}

# ---------------- 启动最近一次部署 ----------------

function Start-LatestDeployment {
    <#
        启动 C:\workshop 下版本号最大的 vigorhub-<ver>\vigorhub.exe。

        按版本数值排序而不是目录名字典序，否则 0.1.10 会排在 0.1.9 前面。
        旧版本实例不用在这里关：新进程启动时的 src/instance.rs 会投递 WM_CLOSE
        请求它走正常退出链路并等待完成。
    #>
    if (-not (Test-Path $Workshop)) {
        throw "$Workshop 不存在 —— 请先执行 just deploy"
    }

    $candidates = @()
    foreach ($dir in (Get-ChildItem -Path $Workshop -Directory -ErrorAction SilentlyContinue)) {
        if (-not $dir.Name.StartsWith("$AppName-")) { continue }
        $raw = $dir.Name.Substring($AppName.Length + 1)
        $parts = $raw.Split('.')
        if ($parts.Count -ne 3) { continue }
        $nums = @()
        $ok = $true
        foreach ($p in $parts) {
            $n = 0
            if (-not [int]::TryParse($p, [ref]$n)) { $ok = $false; break }
            $nums += $n
        }
        if (-not $ok) { continue }
        $exe = Join-Path $dir.FullName $ExeName
        if (-not (Test-Path $exe)) { continue }
        $candidates += , [pscustomobject]@{ Key = $nums; Name = $dir.Name; Exe = $exe }
    }

    if ($candidates.Count -eq 0) {
        throw "$Workshop 下没有可用的 $AppName-<版本>\$ExeName"
    }

    $best = $candidates |
        Sort-Object -Property @{ Expression = { $_.Key[0] } }, @{ Expression = { $_.Key[1] } }, @{ Expression = { $_.Key[2] } } |
        Select-Object -Last 1
    # GUI 程序：不需要控制台，Start-Process 也不会挂一个 cmd 窗口。
    $proc = Start-Process -FilePath $best.Exe -WorkingDirectory (Split-Path -Parent $best.Exe) -PassThru
    Write-Host ("[run] 已启动 {0}：{1} (pid {2})" -f $best.Name, $best.Exe, $proc.Id)
}

# ---------------- 主流程 ----------------

$mode = @($BumpOnly, $NoBump, $RunLatest).Where({ $_ }).Count
if ($mode -gt 1) { throw "-BumpOnly / -NoBump / -RunLatest 只能单独使用" }

if ($RunLatest) {
    Start-LatestDeployment
    return
}

if ($BumpOnly) {
    $r = Invoke-Bump
    Write-Host ("[ver] 构建前先推进版本号：{0} -> {1}" -f $r.Old, $r.New)
    return
}

$span = Get-PackageVersionSpan (Read-TextRaw $CargoToml)
$version = $span.Version
if ($NoBump) {
    Write-Host ("[ver] 版本号: {0}（已由 -BumpOnly 提前推进，本次不再 +1）" -f $version)
} else {
    $r = Invoke-Bump
    $version = $r.New
    Write-Host ("[ver] 版本号: {0} -> {1}（已写回 Cargo.toml）" -f $r.Old, $version)
}

if (-not (Test-Path $Binary)) {
    throw "构建产物不存在：$Binary`n请先执行 cargo build --release"
}

$pids = Get-RunningInstances
if ($pids.Count -gt 0) {
    Write-Host ("[info] 检测到正在运行的 {0}（pid: {1}）。它跑的是旧目录那份；" -f $ExeName, ($pids -join ', '))
    Write-Host "       新版启动时会自动请求旧实例优雅退出，无需先从托盘退出。"
}

$target = Join-Path $Workshop "$AppName-$version"
if (-not (Test-Path $target)) { New-Item -ItemType Directory -Path $target -Force | Out-Null }
$destExe = Join-Path $target $ExeName
# 不清空目录：版本化目录里可能还放着用户的东西，只覆盖 exe 本身。
Copy-Item -Path $Binary -Destination $destExe -Force

# 小组件独立进程随主程序一起部署（缺了它只是没有桌面组件，主程序照常跑）。
if (Test-Path $WidgetBinary) {
    Copy-Item -Path $WidgetBinary -Destination (Join-Path $target $WidgetExeName) -Force
} else {
    Write-Host "[warn] 未找到 $WidgetExeName —— 桌面小组件将不可用（先 cargo build --release）"
}

Write-Host "[done] deploy 完成:"
Write-Host "  $destExe"
if (Test-Path (Join-Path $target $WidgetExeName)) { Write-Host "  $(Join-Path $target $WidgetExeName)" }

# 自检 1：构建产物必须比 Cargo.toml 新（防止「根本没重新构建」就照旧拷贝）
if ((Get-Item $Binary).LastWriteTimeUtc -lt (Get-Item $CargoToml).LastWriteTimeUtc) {
    Write-Host "[warn] target\release\$ExeName 比 Cargo.toml 还旧 —— 这次很可能没有真正重建。"
    Write-Host "       先跑 cargo build --release，再执行 deploy。"
    exit 1
}

# 自检 2：目录名必须等于 exe 内嵌的 FileVersion
$embedded = Get-ExeFileVersion $destExe
if ($null -eq $embedded) {
    Write-Host "[warn] exe 里没有 RT_VERSION 版本资源（可能缺 rc.exe），跳过版本核对；请留意 build.rs 的 warning。"
} elseif ($embedded -ne $version) {
    Write-Host ("[warn] 目录名是 {0}，exe 内嵌 FileVersion 却是 {1} ——" -f $version, $embedded)
    Write-Host "       大概率是「先构建后 bump」留下的旧产物，回头分不清哪个目录是哪个构建。"
    exit 1
} else {
    Write-Host ("[check] exe 内嵌 FileVersion = {0}，与目录名一致 ✔" -f $embedded)
}

# 自检 3：exe 必须是 GUI 子系统。主程序是桌面应用，若按控制台子系统链接，
# 双击 / 开机自启 / 托盘重启都会在桌面上弹出一个黑框 cmd 窗口。
$subsystem = Get-ExeSubsystem $destExe
if ($null -eq $subsystem) {
    Write-Host "[warn] 读不出 exe 的 PE 子系统信息，跳过子系统核对。"
} elseif ($subsystem -eq $ImageSubsystemWindowsGui) {
    Write-Host "[check] exe 子系统 = Windows GUI（启动不弹控制台窗口）✔"
} else {
    Write-Host ("[error] exe 子系统是 {0}（{1} = 控制台，{2} = GUI），启动主界面会弹出 cmd 窗口。" -f $subsystem, $ImageSubsystemWindowsCui, $ImageSubsystemWindowsGui)
    Write-Host "       请检查 src/main.rs 顶部的 #![cfg_attr(windows, windows_subsystem = `"windows`")]。"
    exit 1
}

# 开机自启路径校正由程序启动时自己完成（src/autostart.rs::refresh_if_stale），
# 这个脚本不碰注册表。

# 登记到 lanrepo 的电脑端软件目录（失败只警告，不影响部署）。
# 主程序用 --process vigorhub.exe 明确运行进程；glassdeck 是随包部署的独立
# 进程（由 vigorhub 用 --state/--host 拉起），所以单独登记、只认 glassdeck.exe，
# 并加 --no-start：它不能脱离宿主单独启动。
$lanrepoCmd = Get-Command lanrepo -CommandType Application -ErrorAction SilentlyContinue
if ($lanrepoCmd) {
    & $lanrepoCmd.Source register vigorhub --name "VigorHub" --dir $target --exe $destExe --version $version --source $Root --process vigorhub.exe
    if ($LASTEXITCODE -ne 0) { Write-Host "[warn] lanrepo 登记 vigorhub 失败（不影响部署）" }

    $widgetExe = Join-Path $target $WidgetExeName
    if (Test-Path -LiteralPath $widgetExe) {
        & $lanrepoCmd.Source register glassdeck --name "GlassDeck" --dir $target --exe $widgetExe --version $version --source (Join-Path (Split-Path -Parent $Root) "glassdeck") --process glassdeck.exe --no-start
        if ($LASTEXITCODE -ne 0) { Write-Host "[warn] lanrepo 登记 glassdeck 失败（不影响部署）" }
    }
} else {
    Write-Host "[warn] PATH 里没有 lanrepo，跳过电脑端软件目录登记"
}
