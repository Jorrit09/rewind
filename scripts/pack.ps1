# Builds the recorder and packs it into a Velopack installer in target/velopack.
param(
    [string]$Version,
    [string]$ReleaseNotes
)
$root = Split-Path $PSScriptRoot -Parent

if (-not $Version) { $Version = & (Join-Path $PSScriptRoot 'version.ps1') }

cargo build --release --locked -p rewind-recorder --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$stage = Join-Path $root 'target/pack'
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item $stage -ItemType Directory -ErrorAction Stop | Out-Null
Copy-Item (Join-Path $root 'target/release/rewind-recorder.exe') $stage -ErrorAction Stop

# Every FFmpeg DLL that the program, or one of those DLLs, loads at startup.
$waiting = [Collections.Generic.Queue[string]]::new()
$waiting.Enqueue((Join-Path $stage 'rewind-recorder.exe'))
while ($waiting.Count) {
    $content = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($waiting.Dequeue()))
    foreach ($dll in [regex]::Matches($content, '\b(?:av|sw)[a-z]+-\d+\.dll\b').Value | Sort-Object -Unique) {
        $staged = Join-Path $stage $dll
        if (Test-Path $staged) { continue }
        $source = Join-Path $root "ffmpeg/bin/$dll"
        if (-not (Test-Path $source)) { throw "missing ffmpeg/bin/$dll, run scripts/fetch-ffmpeg.ps1" }
        Copy-Item $source $staged -ErrorAction Stop
        $waiting.Enqueue($staged)
    }
}
if (-not (Test-Path (Join-Path $stage '*.dll'))) { throw 'found no FFmpeg DLLs in rewind-recorder.exe' }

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
