<#
.SYNOPSIS
  Sample a process's CPU, RAM and GPU use once per second and print averages.

.EXAMPLE
  .\scripts\measure.ps1 -Name clipee -Seconds 120
  .\scripts\measure.ps1 -ProcessId 1234
#>
param(
    [int]$ProcessId,
    [string]$Name,
    [int]$Seconds = 60
)

$ErrorActionPreference = 'Stop'
if (-not $ProcessId) {
    if (-not $Name) { throw 'Pass -Name or -ProcessId.' }
    $ProcessId = (Get-Process -Name $Name | Select-Object -First 1).Id
}
$proc = Get-Process -Id $ProcessId
$cores = [Environment]::ProcessorCount
$cpu = @(); $ws = @(); $private = @(); $gpu = @(); $enc = @()
$prevCpu = $proc.TotalProcessorTime.TotalMilliseconds
$prevTime = Get-Date

Write-Host "Measuring $($proc.ProcessName) (pid $ProcessId) for $Seconds s..."
for ($i = 0; $i -lt $Seconds; $i++) {
    # Get-Counter blocks for ~1 s, which doubles as the sample interval.
    $samples = $null
    try {
        $samples = (Get-Counter "\GPU Engine(pid_$($ProcessId)_*)\Utilization Percentage" -ErrorAction Stop).CounterSamples
    } catch {
        Start-Sleep -Seconds 1
    }
    $proc.Refresh()
    if ($proc.HasExited) { break }
    $now = Get-Date
    $total = $proc.TotalProcessorTime.TotalMilliseconds
    $cpu += (($total - $prevCpu) / ($now - $prevTime).TotalMilliseconds) * 100 / $cores
    $prevCpu = $total; $prevTime = $now
    $ws += $proc.WorkingSet64 / 1MB
    $private += $proc.PrivateMemorySize64 / 1MB
    if ($samples) {
        $gpu += ($samples | Measure-Object CookedValue -Sum).Sum
        $enc += ($samples | Where-Object InstanceName -like '*engtype_videoencode*' | Measure-Object CookedValue -Sum).Sum
    }
}

function Avg($values) { if ($values.Count) { ($values | Measure-Object -Average).Average } else { [double]::NaN } }
function Peak($values) { if ($values.Count) { ($values | Measure-Object -Maximum).Maximum } else { [double]::NaN } }

''
'{0,-28} {1,8:N2} avg {2,8:N2} peak' -f 'CPU (% of all cores)', (Avg $cpu), (Peak $cpu)
'{0,-28} {1,8:N1} avg {2,8:N1} peak' -f 'RAM working set (MB)', (Avg $ws), (Peak $ws)
'{0,-28} {1,8:N1} avg {2,8:N1} peak' -f 'RAM private (MB)', (Avg $private), (Peak $private)
'{0,-28} {1,8:N2} avg {2,8:N2} peak' -f 'GPU, all engines (%)', (Avg $gpu), (Peak $gpu)
'{0,-28} {1,8:N2} avg {2,8:N2} peak' -f 'GPU video encoder (%)', (Avg $enc), (Peak $enc)
