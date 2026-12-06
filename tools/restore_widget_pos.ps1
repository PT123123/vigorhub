# Restore the two widget cards to their default positions (primary 96dpi).
$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public class RP {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    public static List<IntPtr> Cards() {
        var l = new List<IntPtr>();
        EnumWindows((h, p) => { var sb = new StringBuilder(64); GetClassName(h, sb, 64);
            if (sb.ToString() == "vigorhub_widget2") l.Add(h); return true; }, IntPtr.Zero);
        return l;
    }
    public static RECT Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
    public static void Place(IntPtr h, int x, int y) { SetWindowPos(h, IntPtr.Zero, x, y, 0, 0, 0x15); }
}
"@
[RP]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$cards = [RP]::Cards()
if ($cards.Count -ne 2) { Write-Output ("cards=" + $cards.Count); exit 1 }
$byWidth = $cards | Sort-Object { $r = [RP]::Rect($_); $r.right - $r.left }
[RP]::Place($byWidth[0], 1203, 383)
[RP]::Place($byWidth[1], 1880, 70)
Start-Sleep -Milliseconds 1500
Write-Output ("frag=" + ([RP]::Rect($byWidth[0]).left) + "," + ([RP]::Rect($byWidth[0]).top))
Write-Output ("sleep=" + ([RP]::Rect($byWidth[1]).left) + "," + ([RP]::Rect($byWidth[1]).top))
