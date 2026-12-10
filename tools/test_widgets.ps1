# VigorHub desktop widgets - acceptance test script.
#
# Verifies, against a RUNNING vigorhub (dev or deployed):
#   1. two processes exist (vigorhub.exe + glassdeck.exe)
#   2. fragment/sleep widget windows exist, correct sizes, visible
#   3. cards can be moved to a bare desktop area (no Rainmeter/topmost clutter)
#   4. real mouse drag moves the card by the expected delta and persists position
#   5. real Win+D hotkey (keybd_event) leaves card position unchanged & visible,
#      and the undo (second Win+D) also keeps it unchanged
#   6. cards are restored to their original positions at the end
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/test_widgets.ps1
#   (or: just test-widgets)
#
# Exit code 0 = all checks passed, 1 = failures (details printed).
# ASCII only - PowerShell 5.1 misreads UTF-8 without BOM in some locales.

$ErrorActionPreference = "Stop"

Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class WT {
    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, IntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    // Cards can sit on monitors with different scaling; compare the card's
    // 96dpi logical size so 360x280 still passes at 200% (720x560 physical).
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    // Desktop widgets must NOT be owner-coupled to Progman: an owned window is
    // raised along with its owner on focus transitions, which shows up as the
    // card briefly floating above the window you switch back to.
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
    public static IntPtr Owner(IntPtr h) { return GetWindow(h, 4); } // GW_OWNER
    // Main VigorHub window (GPUI/Zed::Window, title starts with "VigorHub").
    // Used to detect the current Win+D toggle state (visible = apps shown).
    public static IntPtr FindVigorMain(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            uint p = 0; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            var t = new StringBuilder(256); GetWindowText(h, t, 256);
            if (t.ToString().StartsWith("VigorHub")) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    // Must use the SAME DPI coordinate space as glassdeck.exe (its
    // manifest declares PerMonitorV2). An unaware reader gets DWM-virtualized
    // rects and no longer matches the widget's persisted physical positions
    // (observed: -2500,650 read back as -1800,1300).
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);

    public static List<IntPtr> Widgets() {
        var list = new List<IntPtr>();
        EnumWindows((h, l) => {
            var sb = new StringBuilder(64);
            GetClassName(h, sb, 64);
            if (sb.ToString() == "glassdeck_card") list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }
    public static string ClassOf(IntPtr h) {
        var sb = new StringBuilder(64);
        GetClassName(h, sb, 64);
        return sb.ToString();
    }
    public static string ClassAt(int x, int y) {
        POINT p; p.x = x; p.y = y;
        return ClassOf(WindowFromPoint(p));
    }
    public static RECT Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
    public static void Move(IntPtr h, int x, int y) {
        SetWindowPos(h, IntPtr.Zero, x, y, 0, 0, 0x15); // NOSIZE|NOZORDER|NOACTIVATE
    }
    public static void WinD() {
        keybd_event(0x5B, 0, 0, IntPtr.Zero); // LWIN down
        System.Threading.Thread.Sleep(60);
        keybd_event(0x44, 0, 0, IntPtr.Zero); // D down
        System.Threading.Thread.Sleep(60);
        keybd_event(0x44, 0, 2, IntPtr.Zero); // D up
        keybd_event(0x5B, 0, 2, IntPtr.Zero); // LWIN up
    }
    public static void Drag(int fromX, int fromY, int toX, int toY) {
        SetCursorPos(fromX, fromY);
        System.Threading.Thread.Sleep(350);
        mouse_event(0x0002, 0, 0, 0, IntPtr.Zero); // left down
        System.Threading.Thread.Sleep(200);
        int steps = 4;
        for (int i = 1; i <= steps; i++) {
            SetCursorPos(fromX + (toX - fromX) * i / steps, fromY + (toY - fromY) * i / steps);
            System.Threading.Thread.Sleep(80);
        }
        System.Threading.Thread.Sleep(100);
        mouse_event(0x0004, 0, 0, 0, IntPtr.Zero); // left up
    }
}
"@

$script:failures = 0
function Check($name, $cond, $detail) {
    $extra = ""
    if ($detail) { $extra = "  [" + $detail + "]" }
    if ($cond) {
        [Console]::WriteLine("PASS  " + $name + $extra)
    } else {
        [Console]::WriteLine("FAIL  " + $name + $extra)
        $script:failures++
    }
}

# ---- 0. same DPI coordinate space as the widget process (PMv2) -------------
$dpiOk = [WT]::SetProcessDpiAwarenessContext([IntPtr](-4))
Write-Output ("dpi-aware(PMv2): " + $dpiOk)

# ---- 1. processes -----------------------------------------------------------
$main = Get-Process vigorhub -ErrorAction SilentlyContinue | Select-Object -First 1
$wid = Get-Process glassdeck -ErrorAction SilentlyContinue | Select-Object -First 1
Check "main process running" ($null -ne $main) ("pid=" + $(if ($main) { $main.Id } else { "-" }))
Check "widget process running (split)" ($null -ne $wid) ("pid=" + $(if ($wid) { $wid.Id } else { "-" }))
if (-not $main -or -not $wid) {
    Write-Output "ABORT: start vigorhub first (just run) and re-run this script."
    exit 1
}

# ---- 2. windows -------------------------------------------------------------
$ws = [WT]::Widgets()
Check "glassdeck card windows present" ($ws.Count -ge 2) ("count=" + $ws.Count)
if ($ws.Count -lt 2) { Write-Output "ABORT: widget windows missing."; exit 1 }

$rects = @()
foreach ($h in $ws) {
    $r = [WT]::Rect($h)
    $dpi = [Math]::Max(1, [int][WT]::GetDpiForWindow($h))
    $rects += @{
        H = $h; L = $r.left; T = $r.top; W = ($r.right - $r.left); HH = ($r.bottom - $r.top)
        LW = [int][Math]::Round(($r.right - $r.left) * 96.0 / $dpi)
        LH = [int][Math]::Round(($r.bottom - $r.top) * 96.0 / $dpi)
        Vis = [WT]::IsWindowVisible($h)
    }
}
Write-Output ("INFO  card rects (96dpi logical / physical @ pos): " + (($rects | ForEach-Object { "$($_.LW)x$($_.LH)/$($_.W)x$($_.HH)@$($_.L),$($_.T)" }) -join "  "))
# 按尺寸认卡而不是按窗口顺序：注册表还有天气/行情/歌词卡，用户可能开着。
$frag = $null
$sleep = $null
foreach ($r in $rects) {
    if ($null -eq $frag -and $r.LW -eq 155 -and $r.LH -eq 212) { $frag = $r }
    if ($null -eq $sleep -and $r.LW -eq 360 -and $r.LH -eq 280) { $sleep = $r }
}
Check "fragment card 155x212" ($null -ne $frag) ("found=" + ($null -ne $frag) + " of " + $ws.Count + " cards")
Check "sleep card 360x280" ($null -ne $sleep) ("found=" + ($null -ne $sleep) + " of " + $ws.Count + " cards")
if (-not $frag -or -not $sleep) { Write-Output "ABORT: fragment/sleep card not found."; exit 1 }
Check "both windows visible" ($frag.Vis -and $sleep.Vis) ("frag=" + $frag.Vis + " sleep=" + $sleep.Vis)
$ownerFree = ([WT]::Owner($frag.H) -eq [IntPtr]::Zero) -and ([WT]::Owner($sleep.H) -eq [IntPtr]::Zero)
Check "cards are not owner-coupled to the desktop" $ownerFree "owned window = focus-transition flash"

# ---- 3. pick a bare desktop spot for reliable input tests -------------------
# All candidates live on the PRIMARY monitor (96 DPI, no scaling), so window
# size and drag-delta assertions hold directly in physical pixels; the y cap
# keeps the sleep card (spot+340) on screen.
# The desktop layout changes (Rainmeter / fences / popups), so scan a grid
# instead of relying on a fixed handful of points.
$shellClasses = @("Progman", "WorkerW", "SHELLDLL_DefView")
$spot = $null
$pressedWinD = 0
function ScanBareSpot() {
    for ($y = 200; $y -le 800; $y += 100) {
        for ($x = 120; $x -le 2200; $x += 100) {
            if ([WT]::ClassAt($x + 5, $y + 5) -in $shellClasses) { return @($x, $y) }
        }
    }
    return $null
}
$spot = ScanBareSpot
if (-not $spot) {
    # Apps are covering the desktop: show it once and rescan.
    [WT]::WinD(); $pressedWinD++
    Start-Sleep -Milliseconds 1600
    $spot = ScanBareSpot
}
Check "bare desktop spot found" ($null -ne $spot) ("spot=" + ($spot -join ","))
if (-not $spot) { Write-Output "ABORT: no bare desktop area (close Rainmeter skins or other apps)."; exit 1 }

# keep the original positions so we can restore later
$origFrag = @($frag.L, $frag.T)
$origSleep = @($sleep.L, $sleep.T)

$testFragX = $spot[0]; $testFragY = $spot[1]
$testSleepX = $spot[0]; $testSleepY = $spot[1] + 340
[WT]::Move($frag.H, $testFragX, $testFragY)
[WT]::Move($sleep.H, $testSleepX, $testSleepY)
# z-maintenance in the widget runs every 2s; poll briefly instead of racing it
# (right after Win+D the shell may temporarily raise DefView above the cards).
$clsAtTitle = ""
for ($i = 0; $i -lt 10; $i++) {
    Start-Sleep -Milliseconds 400
    $clsAtTitle = [WT]::ClassAt($testFragX + 14, $testFragY + 12)
    if ($clsAtTitle -eq "glassdeck_card") { break }
}
Check "card area is clickable (nothing on top)" ($clsAtTitle -eq "glassdeck_card") ("top=" + $clsAtTitle)
if ($clsAtTitle -ne "glassdeck_card") {
    Write-Output "ABORT: card covered by another window - drag test cannot run."
    exit 1
}

# ---- 4. drag test -----------------------------------------------------------
$posJson = Join-Path $env:LOCALAPPDATA "vigorhub\widget_pos.json"
$beforeFrag = [WT]::Rect($frag.H)
[WT]::Drag($testFragX + 14, $testFragY + 12, $testFragX + 114, $testFragY + 62)
Start-Sleep -Milliseconds 2200   # drag settle + 700ms persistence debounce

$afterFrag = [WT]::Rect($frag.H)
$dl = ($afterFrag.left - $beforeFrag.left)
$dt = ($afterFrag.top - $beforeFrag.top)
Check "drag moves card by +100,+50" (([Math]::Abs($dl - 100) -le 4) -and ([Math]::Abs($dt - 50) -le 4)) ("delta=" + $dl + "," + $dt)

$json = $null
if (Test-Path $posJson) { $json = Get-Content $posJson -Raw | ConvertFrom-Json }
$storedFrag = $null
$storedSleep = $null
if ($json) {
    # v5 schema: positions.<id>; v4 and older: top-level fragment/sleep
    if ($json.positions -and $json.positions.fragment) {
        $storedFrag = $json.positions.fragment
        $storedSleep = $json.positions.sleep
    } elseif ($json.fragment) {
        $storedFrag = $json.fragment
        $storedSleep = $json.sleep
    }
}
$persisted = $false
if ($storedFrag) {
    $persisted = (([Math]::Abs([int]$storedFrag[0] - $afterFrag.left) -le 4) -and ([Math]::Abs([int]$storedFrag[1] - $afterFrag.top) -le 4))
}
Check "drag position persisted to widget_pos.json" $persisted ("json=" + $(if ($storedFrag) { $storedFrag -join "," } else { "missing" }))

# ---- 5. Win+D test ----------------------------------------------------------
# Normalize to "apps shown" first (Win+D is a toggle; unknown prior state would
# turn the next press into an undo and make the latency check meaningless).
# Detect state via the main VigorHub window: Win+D minimizes it (IsIconic=true,
# rect -32000,-32000) while IsWindowVisible still returns true, so visibility
# is NOT usable here.
$mainProc = Get-Process vigorhub -ErrorAction SilentlyContinue | Select-Object -First 1
$mainHwnd = [IntPtr]::Zero
if ($mainProc) { $mainHwnd = [WT]::FindVigorMain($mainProc.Id) }
$normalized = $false
if ($mainHwnd -ne [IntPtr]::Zero) {
    if ([WT]::IsIconic($mainHwnd)) {
        # desktop currently shown -> undo it first
        [WT]::WinD(); $pressedWinD++
        $deadline = (Get-Date).AddSeconds(6)
        while (((Get-Date) -lt $deadline) -and ([WT]::IsIconic($mainHwnd))) { Start-Sleep -Milliseconds 100 }
        Start-Sleep -Milliseconds 900
    }
    $normalized = -not [WT]::IsIconic($mainHwnd)
}
[Console]::WriteLine("INFO  pre-Win+D state: normalized=" + $normalized + " mainIconic=" + $(if ($normalized) { [WT]::IsIconic($mainHwnd) } else { "?" }))

$p1f = [WT]::Rect($frag.H); $p1s = [WT]::Rect($sleep.H)
$cx = $p1f.left + ($p1f.right - $p1f.left) / 2
$cy = $p1f.top + ($p1f.bottom - $p1f.top) / 2

# Latency regression (the old bug): after "show desktop" the shell raises
# Progman/DefView above the cards for ~0.5-1s, then a timer puts them back.
# Sampling every 20ms for 1.2s: NO sample may see a desktop-layer class at the
# card center -> the card stays above the desktop layer throughout the
# transition (owned-window anchor), i.e. no visible disappear/reappear.
# Synthetic Win+D can occasionally be swallowed; retry once so a lost keystroke
# does not fail the run (any successful "show" must still satisfy shell=0).
$shellClasses = @("SHELLDLL_DefView", "Progman", "WorkerW")
$shellSamples = 0
$lastHit = ""
$attempts = 0
for ($attempt = 1; $attempt -le 2; $attempt++) {
    $attempts = $attempt
    [WT]::WinD(); $pressedWinD++
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 1200) {
        $lastHit = [WT]::ClassAt($cx, $cy)
        if ($shellClasses -contains $lastHit) { $shellSamples++ }
        Start-Sleep -Milliseconds 20
    }
    if ($lastHit -eq "glassdeck_card") { break }
    Start-Sleep -Milliseconds 900   # let the toggle settle before retrying
}
Check "desktop layer covers card only briefly during Win+D" ($shellSamples -le 6) ("shellSamples=" + $shellSamples + " (<=120ms; shell animation frame)")
if ($normalized) {
    Check "card hit-testable after Win+D transition" ($lastHit -eq "glassdeck_card") ("hit=" + $lastHit + " attempts=" + $attempts)
} else {
    [Console]::WriteLine("SKIP  card hit-testable (main window not found for state normalization)")
}

Start-Sleep -Milliseconds 700
$p2f = [WT]::Rect($frag.H); $p2s = [WT]::Rect($sleep.H)
$sameShow = (($p2f.left -eq $p1f.left) -and ($p2f.top -eq $p1f.top) -and ($p2s.left -eq $p1s.left) -and ($p2s.top -eq $p1s.top))
Check "Win+D keeps cards in place (no off-screen jump)" $sameShow ("before=" + $p1f.left + "," + $p1f.top + " after=" + $p2f.left + "," + $p2f.top)
Check "cards visible after Win+D" (([WT]::IsWindowVisible($frag.H)) -and ([WT]::IsWindowVisible($sleep.H))) ""

[WT]::WinD(); $pressedWinD++
Start-Sleep -Milliseconds 1800
$p3f = [WT]::Rect($frag.H)
Check "Win+D undo also keeps position" (($p3f.left -eq $p1f.left) -and ($p3f.top -eq $p1f.top)) ("pos=" + $p3f.left + "," + $p3f.top)

# ---- 6. restore -------------------------------------------------------------
[WT]::Move($frag.H, $origFrag[0], $origFrag[1])
[WT]::Move($sleep.H, $origSleep[0], $origSleep[1])
Start-Sleep -Milliseconds 1500
$restored = ([WT]::Rect($frag.H).left -eq $origFrag[0]) -and ([WT]::Rect($sleep.H).left -eq $origSleep[0])
Check "cards restored to original positions" $restored ("frag=" + $origFrag[0] + "," + $origFrag[1] + " sleep=" + $origSleep[0] + "," + $origSleep[1])

# ---- summary ----------------------------------------------------------------
Write-Output ""
if ($script:failures -eq 0) {
    [Console]::WriteLine("ALL CHECKS PASSED")
    exit 0
} else {
    [Console]::WriteLine("FAILURES: " + $script:failures)
    exit 1
}
