<#
Sample the four memory metrics that matter for this app.

Working Set alone is misleading here: gpui's D3D11 allocations are committed but
mostly non-resident, so a window open/close cycle can leak ~64 MiB of commit while
the working set barely moves. Always look at Commit and GPU together.

Usage:
  powershell -ExecutionPolicy Bypass -File scripts/mem-watch.ps1
  powershell -ExecutionPolicy Bypass -File scripts/mem-watch.ps1 -Seconds 120
#>
param(
    [string]$Name = 'senano-gpui-dltool-ai',
    [int]$Seconds = 60
)

$ErrorActionPreference = 'SilentlyContinue'

for ($i = 0; $i -lt $Seconds; $i++) {
    $p = Get-Process $Name | Select-Object -First 1
    if (-not $p) {
        Write-Host 'process exited'
        break
    }

    $privWs = (Get-Counter "\Process($Name)\Working Set - Private").CounterSamples[0].CookedValue
    $gpu = (Get-Counter '\GPU Process Memory(*)\Total Committed').CounterSamples |
        Where-Object { $_.InstanceName -like "pid_$($p.Id)_*" } |
        Measure-Object -Property CookedValue -Sum

    '{0:HH:mm:ss}  WS={1,7:N1}  PrivWS={2,7:N1}  Commit={3,7:N1}  GPU={4,7:N1}  Thr={5,3}  Hnd={6,5}' -f `
        (Get-Date), ($p.WorkingSet64 / 1MB), ($privWs / 1MB), ($p.PrivateMemorySize64 / 1MB), ($gpu.Sum / 1MB), $p.Threads.Count, $p.HandleCount

    Start-Sleep -Seconds 1
}
