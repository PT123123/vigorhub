# Diagnostic probe: Win+D latency of vigorhub widget cards.
# Samples every ~20ms: card rect, visibility, WindowFromPoint class at card
# center, and the z-order neighbor ABOVE the card (GW_HWNDPREV).
$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public class WP {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
    public static List<IntPtr> Cards() {
        var l = new List<IntPtr>();
        EnumWindows((h, p) => { var sb = new StringBuilder(64); GetClassName(h, sb, 64);
            if (sb.ToString() == "vigorhub_widget2") l.Add(h); return true; }, IntPtr.Zero);
        return l;
    }
    public static string ClassOf(IntPtr h) {
        if (h == IntPtr.Zero) return "none";
        var sb = new StringBuilder(64); GetClassName(h, sb, 64); return sb.ToString();
    }
    public static RECT Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
    public static string CenterClass(IntPtr h) {
        RECT r = Rect(h); POINT p; p.x = (r.left + r.right) / 2; p.y = (r.top + r.bottom) / 2;
        return ClassOf(WindowFromPoint(p));
    }
    public static string AboveClass(IntPtr h) { return ClassOf(GetWindow(h, 3)); }   // GW_HWNDPREV
    public static void WinD() {
        keybd_event(0x5B, 0, 0, IntPtr.Zero);
        System.Threading.Thread.Sleep(50);
        keybd_event(0x44, 0, 0, IntPtr.Zero);
        System.Threading.Thread.Sleep(50);
        keybd_event(0x44, 0, 2, IntPtr.Zero);
        keybd_event(0x5B, 0, 2, IntPtr.Zero);
    }
}
"@
[WP]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$cards = [WP]::Cards()
$cards = $cards | Sort-Object { $r = [WP]::Rect($_); $r.right - $r.left }
if ($cards.Count -ne 2) { Write-Output ("cards=" + $cards.Count); exit 1 }

function State($tag) {
    $f = [WP]::Rect($cards[0]); $s = [WP]::Rect($cards[1])
    $fc = [WP]::CenterClass($cards[0]); $sc = [WP]::CenterClass($cards[1])
    $fa = [WP]::AboveClass($cards[0]); $sa = [WP]::AboveClass($cards[1])
    $fv = [WP]::IsWindowVisible($cards[0]); $sv = [WP]::IsWindowVisible($cards[1])
    return ("{0} frag=({1},{2}) visF={3} hitF={4} aboveF={5} | sleep=({6},{7}) visS={8} hitS={9} aboveS={10}" -f $tag, $f.left, $f.top, $fv, $fc, $fa, $s.left, $s.top, $sv, $sc, $sa)
}

Write-Output ("t0 " + (State "start"))
$sw = [System.Diagnostics.Stopwatch]::StartNew()
[WP]::WinD()
$prev = ""
$last = $null
while ($sw.ElapsedMilliseconds -lt 3000) {
    $st = State ""
    if ($st -ne $prev) { $t = $sw.ElapsedMilliseconds; Write-Output ("+{0}ms {1}" -f $t, $st); $prev = $st }
    Start-Sleep -Milliseconds 20
}
Write-Output "--- undo ---"
$sw2 = [System.Diagnostics.Stopwatch]::StartNew()
[WP]::WinD()
$prev = ""
while ($sw2.ElapsedMilliseconds -lt 3000) {
    $st = State ""
    if ($st -ne $prev) { $t = $sw2.ElapsedMilliseconds; Write-Output ("+{0}ms {1}" -f $t, $st); $prev = $st }
    Start-Sleep -Milliseconds 20
}
