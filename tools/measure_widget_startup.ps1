# VigorHub startup latency sampler: from launching vigorhub.exe to both
# desktop widget windows being alive and visible (main process GPU init,
# widget process spawn, D3D11/D2D init, first layered frame).
#
# Usage (NO vigorhub instances running!):
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/measure_widget_startup.ps1 -Exe "target\release\vigorhub.exe"
#
# Prints elapsed milliseconds and leaves the app running. Run it twice per
# build and report the median. ASCII only (PS 5.1 reads BOM-less files as ANSI).

param([string]$Exe = "target\release\vigorhub.exe")
$ErrorActionPreference = "Stop"

$full = (Resolve-Path $Exe).Path
if (-not (Test-Path $full)) { Write-Output "ABORT: exe not found: $full"; exit 1 }
$procName = [System.IO.Path]::GetFileNameWithoutExtension($full)
if (Get-Process $procName -ErrorAction SilentlyContinue) {
    Write-Output ("ABORT: " + $procName + " is already running - close it first.")
    exit 1
}
# Starting the main exe must not inherit an orphan widget process (singleton).
if (($procName -eq "vigorhub") -and (Get-Process vigorhub-widget -ErrorAction SilentlyContinue)) {
    Write-Output "ABORT: a vigorhub-widget.exe is already running - close it first."
    exit 1
}

Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public class ST {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    public static int WidgetCards() {
        int n = 0;
        EnumWindows((h, l) => {
            var sb = new StringBuilder(64); GetClassName(h, sb, 64);
            if (sb.ToString() == "vigorhub_widget2" && IsWindowVisible(h)) n++;
            return true;
        }, IntPtr.Zero);
        return n;
    }
}
"@

$sw = [System.Diagnostics.Stopwatch]::StartNew()
Start-Process -FilePath $full | Out-Null
$cards = 0
while ($sw.ElapsedMilliseconds -lt 20000) {
    $cards = [ST]::WidgetCards()
    if ($cards -eq 2) { break }
    Start-Sleep -Milliseconds 20
}
$elapsed = $sw.ElapsedMilliseconds
if ($cards -eq 2) {
    Write-Output ("startup_ok elapsed_ms=" + $elapsed + " cards=" + $cards + " exe=" + $full)
} else {
    Write-Output ("FAILED cards=" + $cards + " elapsed_ms=" + $elapsed + " exe=" + $full)
    exit 1
}
