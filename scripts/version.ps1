# Prints the workspace version from Cargo.toml.
$manifest = Get-Content (Join-Path (Split-Path $PSScriptRoot -Parent) 'Cargo.toml') -Raw
$version = [regex]::Match($manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
if (-not $version) { throw 'no version in Cargo.toml' }
$version
