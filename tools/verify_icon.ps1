<#
.SYNOPSIS
    核验 exe 里是否真的内嵌了图标（纯读文件解析 PE 资源目录，不调用任何系统 API）。

.PARAMETER ExePath
    要检查的 exe 路径；默认是 target\debug\vigorhub.exe。

.DESCRIPTION
    排查顺序里这是第 1 步：先确认 RT_GROUP_ICON / RT_ICON 存在、条目几个，
    再谈图标长什么样。运行期 API（setWindowIcon 一类）永远改不到这份构建期资源。

    原本是 Python 版（tools/verify_icon.py），改成 PowerShell：整个仓库不再依赖 Python。
#>
param(
    [string]$ExePath
)

$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $ExePath = Join-Path $Root "target\debug\vigorhub.exe"
}

$rtIcon = 3
$rtGroupIcon = 14

# 资源目录里的偏移：高位是「指向子目录」标志，掩码后才是真正的相对偏移。
$flagSubDir = [uint64]2147483648
$maskOffset = [uint64]2147483647

function Read-PeInfo([byte[]]$data) {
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
    $resourceRva = [uint64][BitConverter]::ToUInt32($data, $ddOff + 16)
    $resourceSize = [uint64][BitConverter]::ToUInt32($data, $ddOff + 20)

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
    return [pscustomobject]@{
        ResourceRva  = $resourceRva
        ResourceSize = $resourceSize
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

function Get-IconEntries([byte[]]$data, [int]$base, [int]$rel, $pe) {
    # RT_ICON 层每个条目：@(id, lang, 数据字节)。
    $out = @()
    foreach ($e in (Get-ResourceEntries $data $base $rel)) {
        if (($e.Offset -band $flagSubDir) -eq 0) { continue }
        foreach ($lang in (Get-ResourceEntries $data $base ([int]($e.Offset -band $maskOffset)))) {
            # IMAGE_RESOURCE_DATA_ENTRY
            $p = $base + [int]($lang.Offset -band $maskOffset)
            $dataRva = [uint64][BitConverter]::ToUInt32($data, $p)
            $size = [int][BitConverter]::ToUInt32($data, $p + 4)
            $off = Convert-RvaToOffset $pe $dataRva
            $raw = $data[$off..($off + $size - 1)]
            $out += [pscustomobject]@{ Id = $e.Id; Lang = $lang.Id; Raw = $raw }
        }
    }
    return $out
}

function Describe-Icon([byte[]]$raw) {
    if ($raw.Length -ge 8 -and $raw[0] -eq 0x89 -and $raw[1] -eq 0x50) {
        # PNG 的 IHDR 里宽高是大端
        $w = ([int]$raw[16] -shl 24) -bor ([int]$raw[17] -shl 16) -bor ([int]$raw[18] -shl 8) -bor [int]$raw[19]
        $h = ([int]$raw[20] -shl 24) -bor ([int]$raw[21] -shl 16) -bor ([int]$raw[22] -shl 8) -bor [int]$raw[23]
        return "PNG $w`x$h"
    }
    if ($raw.Length -ge 40 -and [BitConverter]::ToUInt32($raw, 0) -eq 40) {
        $w = [BitConverter]::ToInt32($raw, 4)
        $h = [BitConverter]::ToInt32($raw, 8)
        return "DIB $w`x$([Math]::Abs($h) / 2)"
    }
    return "未知格式 ($($raw.Length) bytes)"
}

if (-not (Test-Path $ExePath)) {
    throw "找不到 exe：$ExePath"
}

$data = [System.IO.File]::ReadAllBytes($ExePath)
$pe = Read-PeInfo $data
$base = Convert-RvaToOffset $pe $pe.ResourceRva
Write-Host "exe           : $ExePath"
Write-Host (".rsrc         : RVA 0x{0:x}, size {1} bytes" -f $pe.ResourceRva, $pe.ResourceSize)

$types = @{}
foreach ($e in (Get-ResourceEntries $data $base 0)) {
    if (($e.Id -eq $rtIcon -or $e.Id -eq $rtGroupIcon) -and ($e.Offset -band $flagSubDir)) {
        $types[$e.Id] = [int]($e.Offset -band $maskOffset)
    }
}

$groups = 0
if ($types.ContainsKey($rtGroupIcon)) {
    $groups = @(Get-ResourceEntries $data $base $types[$rtGroupIcon]).Count
}
$icons = @()
if ($types.ContainsKey($rtIcon)) {
    $icons = @(Get-IconEntries $data $base $types[$rtIcon] $pe)
}
Write-Host "RT_GROUP_ICON : $groups 组"
Write-Host "RT_ICON       : $($icons.Count) 幅"
foreach ($icon in $icons) {
    Write-Host ("  id={0,-3} lang={1,-5} {2}" -f $icon.Id, $icon.Lang, (Describe-Icon $icon.Raw))
}

if ($groups -gt 0 -and $icons.Count -ge 1) {
    Write-Host "结论：exe 已内嵌图标资源 ✔"
    exit 0
}
Write-Host "结论：exe 没有图标资源（会显示 Windows 默认图标）✘"
exit 1
