<#
.SYNOPSIS
  Record the screen with FFmpeg's desktop grabber and a hardware encoder, and measure what
  it costs. This is roughly the lowest cost possible on this PC, the number Clipee should
  get close to.

.EXAMPLE
  .\scripts\baseline.ps1 -Encoder h264_nvenc      # NVIDIA
  .\scripts\baseline.ps1 -Encoder h264_amf        # AMD
  .\scripts\baseline.ps1 -Encoder h264_qsv        # Intel
#>
param(
    [ValidateSet('h264_nvenc', 'hevc_nvenc', 'h264_amf', 'hevc_amf', 'h264_qsv', 'hevc_qsv')]
    [string]$Encoder = 'h264_nvenc',
    [int]$Seconds = 60,
    [int]$Monitor = 0,
    [int]$Fps = 60,
    [string]$Bitrate = '20M',
    [string]$Ffmpeg = 'ffmpeg'
)

$ErrorActionPreference = 'Stop'
$out = Join-Path $env:TEMP "clipee-baseline-$Encoder.mp4"
$ffArgs = @('-hide_banner', '-loglevel', 'warning', '-y',
    '-f', 'lavfi', '-i', "ddagrab=output_idx=$($Monitor):framerate=$Fps")
if ($Encoder -like '*_qsv') {
    # Quick Sync needs the captured D3D11 frames mapped to a QSV surface.
    $ffArgs += @('-vf', 'hwmap=derive_device=qsv,format=qsv')
}
$ffArgs += @('-c:v', $Encoder, '-b:v', $Bitrate, '-g', ($Fps * 2), '-bf', '0', '-t', $Seconds, $out)

Write-Host "Recording $Seconds s with $Encoder (video only) to $out"
$p = Start-Process -FilePath $Ffmpeg -ArgumentList $ffArgs -PassThru -NoNewWindow
Start-Sleep -Seconds 2   # let FFmpeg start up before sampling
& (Join-Path $PSScriptRoot 'measure.ps1') -ProcessId $p.Id -Seconds ([Math]::Max(5, $Seconds - 4))
$p.WaitForExit()
if ($p.ExitCode -ne 0) { Write-Warning "FFmpeg exited with code $($p.ExitCode)" }
