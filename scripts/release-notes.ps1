# Writes the CHANGELOG.md section of one version to a file, for the installer and the GitHub release.
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Output
)
$changelog = Get-Content (Join-Path (Split-Path $PSScriptRoot -Parent) 'CHANGELOG.md') -Raw
$section = [regex]::Match($changelog, "(?ms)^## $([regex]::Escape($Version))[ \t]*\r?\n(.*?)(?=^## |\z)")
if (-not $section.Success) { throw "CHANGELOG.md has no section for $Version" }
$notes = $section.Groups[1].Value.Trim()
if (-not $notes) { throw "the CHANGELOG.md section for $Version is empty" }
New-Item (Split-Path $Output -Parent) -ItemType Directory -Force | Out-Null
Set-Content $Output $notes -Encoding utf8
