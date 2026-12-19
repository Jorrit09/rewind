# Builds the recorder and packs it into a Velopack installer in target/velopack.
param(
    [string]$Version,
    [string]$ReleaseNotes
)
$root = Split-Path $PSScriptRoot -Parent

if (-not $Version) {
    $manifest = Get-Content (Join-Path $root 'Cargo.toml') -Raw
    $Version = [regex]::Match($manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
}

cargo build --release --locked -p rewind-recorder --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$stage = Join-Path $root 'target/pack'
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item $stage -ItemType Directory -ErrorAction Stop | Out-Null
Copy-Item (Join-Path $root 'target/release/rewind-recorder.exe') $stage -ErrorAction Stop
foreach ($dll in 'avcodec-*.dll', 'avformat-*.dll', 'avutil-*.dll', 'swresample-*.dll') {
    $found = Get-ChildItem (Join-Path $root "ffmpeg/bin/$dll") -ErrorAction SilentlyContinue
    if (-not $found) { throw "missing ffmpeg/bin/$dll, run scripts/fetch-ffmpeg.ps1" }
    $found | Copy-Item -Destination $stage -ErrorAction Stop
}

$arguments = @(
    'pack',
    '--packId', 'Rewind.App',
    '--packVersion', $Version,
    '--packTitle', 'Rewind',
    '--packAuthors', 'Rewind',
    '--packDir', $stage,
    '--mainExe', 'rewind-recorder.exe',
    '--icon', (Join-Path $root 'assets/brand/app/app-icon.ico'),
    '--shortcuts', 'StartMenuRoot',
    '--outputDir', (Join-Path $root 'target/velopack')
)
if ($ReleaseNotes) { $arguments += '--releaseNotes', $ReleaseNotes }
vpk @arguments
if ($LASTEXITCODE -ne 0) { throw 'vpk pack failed' }
