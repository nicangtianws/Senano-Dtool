<#
M5/NFR-01: measure cold start time until the main window ("Senano Dtool") is visible.

NOTE: this script stops any running instance before each run, so the single-instance
mutex is free and every run is a real cold start.

Usage:
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/startup-time.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/startup-time.ps1 -Runs 5
#>
param(
    [string]$ExePath = (Join-Path $PSScriptRoot '..\target\release\senano-dtool.exe'),
    [int]$Runs = 3
)

if (-not ('StartupWin' -as [type])) {
    Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class StartupWin {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
"@
}

function Find-MainWindow([int]$procId) {
    $script:startupMain = [IntPtr]::Zero
    $cb = [StartupWin+EnumProc] {
        param($h, $l)
        $owner = 0
        [StartupWin]::GetWindowThreadProcessId($h, [ref]$owner) | Out-Null
        if ($owner -eq $procId -and [StartupWin]::IsWindowVisible($h)) {
            $sb = New-Object System.Text.StringBuilder 256
            [StartupWin]::GetWindowTextW($h, $sb, 256) | Out-Null
            if ($sb.ToString() -eq 'Senano Dtool') { $script:startupMain = $h }
        }
        return $true
    }
    [StartupWin]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
    return $script:startupMain
}

$ExePath = (Resolve-Path $ExePath).Path
$results = @()

for ($i = 1; $i -le $Runs; $i++) {
    $names = @([IO.Path]::GetFileNameWithoutExtension($ExePath), 'senano-dtool', 'senano-gpui-dltool-ai') | Select-Object -Unique
    foreach ($n in $names) {
        Get-Process -Name $n -ErrorAction SilentlyContinue | Stop-Process -Force
    }
    Start-Sleep -Milliseconds 600

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $ExePath -PassThru
    $visibleMs = -1
    while ($sw.ElapsedMilliseconds -lt 8000) {
        if ((Find-MainWindow $p.Id) -ne [IntPtr]::Zero) {
            $visibleMs = $sw.ElapsedMilliseconds
            break
        }
        Start-Sleep -Milliseconds 10
    }
    $sw.Stop()

    if ($visibleMs -ge 0) {
        $results += $visibleMs
        "run {0}: window visible in {1} ms" -f $i, $visibleMs
    } else {
        "run {0}: TIMEOUT (no main window within 8s)" -f $i
    }
}

if ($results.Count -gt 0) {
    $avg = [math]::Round(($results | Measure-Object -Average).Average, 0)
    $min = ($results | Measure-Object -Minimum).Minimum
    $max = ($results | Measure-Object -Maximum).Maximum
    "startup: avg={0} ms, min={1} ms, max={2} ms (NFR-01 target <= 2000 ms)" -f $avg, $min, $max
}

# Leave one instance running for manual inspection.
Start-Process -FilePath $ExePath | Out-Null
