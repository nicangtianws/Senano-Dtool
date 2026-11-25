<#
P0 regression: close the main window to tray, then reopen it by starting the exe
again (single-instance activation, same path as tray -> Open Main).

Expected after the P0 fixes:
  - the HWND stays the same across hide/show;
  - WS / PrivWS / Commit / GPU stay flat (no linear growth).

Before the P0 fixes (destroy + recreate):
  - Commit grew ~64 MiB and GPU ~93 MiB per cycle; closed windows were destroyed.

Usage:
  powershell -ExecutionPolicy Bypass -File scripts/window-cycle-test.ps1 -Cycles 5
#>
param(
    [string]$Name = 'senano-gpui-dltool-ai',
    [string]$ExePath = (Join-Path $PSScriptRoot '..\target\release\senano-gpui-dltool-ai.exe'),
    [int]$Cycles = 5
)

if (-not ('P0Win' -as [type])) {
    Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class P0Win {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
}
"@
}

function Get-MainHwnd([int]$procId) {
    $script:p0main = [IntPtr]::Zero
    $cb = [P0Win+EnumProc] {
        param($h, $l)
        $owner = 0
        [P0Win]::GetWindowThreadProcessId($h, [ref]$owner) | Out-Null
        if ($owner -eq $procId) {
            $sb = New-Object System.Text.StringBuilder 256
            [P0Win]::GetWindowTextW($h, $sb, 256) | Out-Null
            if ($sb.ToString() -eq 'Senano Dtool') { $script:p0main = $h }
        }
        return $true
    }
    [P0Win]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
    return $script:p0main
}

function Show-Metrics([string]$tag) {
    $p = Get-Process $Name | Select-Object -First 1
    if (-not $p) {
        Write-Host "[$tag] process exited"
        return
    }
    $privWs = (Get-Counter "\Process($Name)\Working Set - Private").CounterSamples[0].CookedValue
    $gpu = (Get-Counter '\GPU Process Memory(*)\Total Committed').CounterSamples |
        Where-Object { $_.InstanceName -like "pid_$($p.Id)_*" } |
        Measure-Object -Property CookedValue -Sum
    $hwnd = Get-MainHwnd $p.Id
    '[{0}] hwnd=0x{1:X} visible={2}  WS={3,7:N1}  PrivWS={4,7:N1}  Commit={5,7:N1}  GPU={6,7:N1}  Hnd={7}' -f `
        $tag, $hwnd.ToInt64(), [P0Win]::IsWindowVisible($hwnd), ($p.WorkingSet64 / 1MB), ($privWs / 1MB), ($p.PrivateMemorySize64 / 1MB), ($gpu.Sum / 1MB), $p.HandleCount
}

$p = Get-Process $Name | Select-Object -First 1
if (-not $p) {
    throw "process '$Name' is not running; start the release build first"
}

Show-Metrics 'start'

for ($i = 1; $i -le $Cycles; $i++) {
    $hwnd = Get-MainHwnd $p.Id
    if ($hwnd -eq [IntPtr]::Zero) {
        throw 'main window not found'
    }

    # WM_CLOSE == clicking the X; the app now hides instead of destroying the window.
    $result = [IntPtr]::Zero
    [P0Win]::SendMessageTimeoutW($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero, 2, 5000, [ref]$result) | Out-Null
    Start-Sleep -Seconds 2
    Show-Metrics "closed-$i"

    # Single-instance activation == tray -> Open Main.
    Start-Process -FilePath $ExePath | Out-Null
    Start-Sleep -Seconds 3
    Show-Metrics "reopened-$i"
}
