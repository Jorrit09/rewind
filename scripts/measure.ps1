<#
Measures a game's frame rate without and then with the recorder, using PresentMon.
Run from an elevated PowerShell, then switch to the game within -Delay seconds and keep a scene
that stays the same. A beep marks the start of each run, two beeps mark the end:

  .\scripts\measure.ps1 -Game RocketLeague

Needs a release build of rewind-recorder, a config with a hotkey and tools\PresentMon.exe.
#>
param(
    [Parameter(Mandatory)] [string] $Game,
    [ValidateRange(30, 600)] [int] $Seconds = 60,
    [ValidateRange(0, 120)] [int] $Delay = 15,
    [string] $PresentMon = "$PSScriptRoot\..\tools\PresentMon.exe"
)

$ErrorActionPreference = 'Stop'
$root = Resolve-Path "$PSScriptRoot\.."
$recorder = Join-Path $root 'target\release\rewind-recorder.exe'
$results = Join-Path $root 'target\measure'
$logs = Join-Path $env:LOCALAPPDATA 'Rewind\logs'

$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'run this from an elevated PowerShell (PresentMon needs it)'
}
foreach ($file in $PresentMon, $recorder) {
    if (-not (Test-Path $file)) { throw "missing $file" }
}
$process = Get-Process -Name $Game -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $process) { throw "$Game is not running; give the process name without .exe" }
if (Get-Process -Name 'rewind-recorder' -ErrorAction SilentlyContinue) { throw 'stop the running recorder first' }
New-Item -ItemType Directory -Force $results | Out-Null

function Measure-Frames([string] $label) {
    $csv = Join-Path $results "$Game-$label.csv"
    Remove-Item $csv -ErrorAction SilentlyContinue
    Write-Host "measuring $label Rewind for $Seconds s..."
    [console]::Beep(880, 200)
    & $PresentMon --process_id $process.Id --output_file $csv --timed $Seconds --terminate_after_timed --stop_existing_session --no_console_stats | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "PresentMon failed with exit code $LASTEXITCODE" }
    $rows = @(Import-Csv $csv)
    if ($rows.Count -eq 0) { throw "PresentMon recorded no frames for $Game" }
    if ('MsBetweenPresents' -notin $rows[0].PSObject.Properties.Name) { throw "no MsBetweenPresents column in $csv" }
    $main = $rows | Group-Object SwapChainAddress | Sort-Object Count -Descending | Select-Object -First 1
    $times = $main.Group | ForEach-Object {
        $ms = 0.0
        if ([double]::TryParse($_.MsBetweenPresents, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$ms) -and $ms -gt 0) { $ms }
    } | Sort-Object
    if (-not $times) { throw "no usable frame times in $csv" }
    $total = ($times | Measure-Object -Sum).Sum
    $slowest = $times | Select-Object -Last ([math]::Max(1, [int][math]::Floor($times.Count / 100)))
    [pscustomobject]@{
        Rewind       = $label
        Frames       = $times.Count
        'Avg FPS'    = [math]::Round(1000 * $times.Count / $total, 1)
        '1% low FPS' = [math]::Round(1000 / ($slowest | Measure-Object -Average).Average, 1)
    }
}

Write-Host "switch to the game now, measuring starts in $Delay s"
Start-Sleep -Seconds $Delay

$without = Measure-Frames 'without'

$env:PATH = "$(Join-Path $root 'ffmpeg\bin');$env:PATH"
$running = Start-Process $recorder -PassThru
try {
    Start-Sleep -Seconds 5
    if ($running.HasExited) { throw "the recorder stopped, see $logs" }
    $from = (Get-Date).ToUniversalTime()
    $with = Measure-Frames 'with'
    $to = (Get-Date).ToUniversalTime()
}
finally {
    Stop-Process -Id $running.Id -ErrorAction SilentlyContinue
}

[console]::Beep(880, 200); [console]::Beep(660, 300)
$without, $with | Format-Table -AutoSize
$change = [math]::Round(100 * ($with.'Avg FPS' - $without.'Avg FPS') / $without.'Avg FPS', 1)
Write-Host "average FPS change: $change %"
Write-Host 'recorder stats during the run:'
Get-ChildItem $logs -Filter 'recorder*.log' | Get-Content | Where-Object {
    $_ -match 'rewind_recorder::stats' -and $_.Length -ge 19 -and
    ([datetime]$_.Substring(0, 19)) -ge $from -and ([datetime]$_.Substring(0, 19)) -le $to
} | ForEach-Object { Write-Host $_.Substring($_.IndexOf('fps=')) }
