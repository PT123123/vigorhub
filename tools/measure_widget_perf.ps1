# VigorHub desktop widget performance sampler.
#
# Prints idle CPU / memory / threads / handles for vigorhub.exe and
# vigorhub-widget.exe, plus per-process GPU engine utilization (if the
# GPU Engine performance counters are available).
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/measure_widget_perf.ps1 [-Seconds 10]
#
# Notes:
# - CPU is sampled as the delta of Process.TotalProcessorTime over the window,
#   reported as % of ONE core (divide by logical CPU count for system %).
# - Start vigorhub first (`just run` or the deployed build); the widget process
#   is spawned by the main process.
# - ASCII only (Windows PowerShell 5.1 reads BOM-less files as ANSI).

param([int]$Seconds = 10)
$ErrorActionPreference = "Stop"

function Snap($proc) {
    return @{
        CPU = $proc.CPU
        WS = $proc.WorkingSet64
        Private = $proc.PrivateMemorySize64
        Threads = $proc.Threads.Count
        Handles = $proc.HandleCount
    }
}

function Report($name, $pid_, $before, $after) {
    $cpuPct = ($after.CPU - $before.CPU) / $Seconds * 100.0
    [Console]::WriteLine(("{0}: pid={1} cpu={2:N1}%_of_one_core ws={3:N1}MB private={4:N1}MB threads={5} handles={6}" -f `
        $name, $pid_, $cpuPct, ($after.WS / 1MB), ($after.Private / 1MB), $after.Threads, $after.Handles))
}

$main = Get-Process vigorhub -ErrorAction SilentlyContinue | Select-Object -First 1
$wid = Get-Process vigorhub-widget -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $main -or -not $wid) {
    Write-Output "ABORT: start vigorhub first (just run); both processes must be alive."
    exit 1
}

$mBefore = Snap $main
$wBefore = Snap $wid
# GPU engine utilization: counter instances are named pid_<pid>_luid_..._eng_N
$mainPid = $main.Id
$widPid = $wid.Id
function GpuSample($pid_) {
    try {
        $s = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -SampleInterval 1 -MaxSamples 1 -ErrorAction Stop)
        $items = $s.CounterSamples | Where-Object { $_.InstanceName -match ("pid_" + $pid_ + "_") }
        if (-not $items) { return 0.0 }
        return [double](($items | Measure-Object CookedValue -Sum).Sum)
    } catch {
        return -1.0
    }
}

Start-Sleep -Seconds $Seconds
$mAfter = Snap $main
$wAfter = Snap $wid

Report "main  " $main.Id $mBefore $mAfter
Report "widget" $wid.Id $wBefore $wAfter

$gMain = GpuSample $mainPid
$gWid = GpuSample $widPid
if ($gMain -lt 0) {
    Write-Output "gpu: counters unavailable (GPU Engine performance counters need Windows 10 1709+)"
} elseif (($gMain + $gWid) -eq 0) {
    Write-Output "gpu: 0.0% (idle sampling, no GPU work during the window)"
} else {
    [Console]::WriteLine(("gpu: main={0:N1}% widget={1:N1}% (sum over engine instances)" -f $gMain, $gWid))
}
