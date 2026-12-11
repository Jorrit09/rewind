$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$url = 'https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n8.1.3-1018-g945159fc5b-win64-gpl-shared-8.1.zip'
$sha256 = 'C857D67074B27EBBE31F22AAFFEA840DBF471D199C141B7FA89F1F18C28C4022'

$target = Join-Path (Split-Path $PSScriptRoot) 'ffmpeg'
if (Test-Path (Join-Path $target 'lib/avcodec.lib')) {
    exit 0
}

$work = Join-Path ([IO.Path]::GetTempPath()) "rewind-ffmpeg-$PID"
New-Item -ItemType Directory $work | Out-Null
try {
    $zip = Join-Path $work 'ffmpeg.zip'
    Invoke-WebRequest $url -OutFile $zip
    if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) {
        throw 'FFmpeg download does not match the expected SHA-256'
    }
    Expand-Archive $zip (Join-Path $work 'x')
    Remove-Item $target -Recurse -Force -ErrorAction SilentlyContinue
    Move-Item (Get-ChildItem (Join-Path $work 'x') -Directory)[0].FullName $target
}
finally {
    Remove-Item $work -Recurse -Force
}
