# Builds the release installer and electron-updater's latest.yml into dist\.
#   powershell -ExecutionPolicy Bypass -File installer\build.ps1
# The binary is built with ADACIK_UPDATER=1 (the updater is on only in release builds, see
# net::update). Upload both files of dist\ to the GitHub release of the same version.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$ver = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$nsis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
if (-not (Test-Path $nsis)) { throw "makensis bulunamadı: $nsis (winget install NSIS.NSIS)" }

$env:ADACIK_UPDATER = '1'
cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE -ne 0) { throw 'cargo build başarısız' }
$target = (cargo metadata --format-version 1 --no-deps --manifest-path "$root\Cargo.toml" | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'release\adacik.exe'

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$name = "Nesos-Setup-$ver.exe"
$setup = Join-Path $dist $name
& $nsis /V2 "/DVERSION=$ver" "/DSRC_EXE=$exe" "/DOUTFILE=$setup" "$PSScriptRoot\nesos.nsi"
if ($LASTEXITCODE -ne 0) { throw 'makensis başarısız' }

# electron-updater's feed: base64 SHA-512 and size of the setup file.
$sha = [Convert]::ToBase64String([Security.Cryptography.SHA512]::Create().ComputeHash([IO.File]::ReadAllBytes($setup)))
$size = (Get-Item $setup).Length
$date = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ss.fffZ")
# WriteAllText: UTF-8 without BOM (Windows PowerShell 5.1's Set-Content would add one).
$yml = "version: $ver`nfiles:`n  - url: $name`n    sha512: $sha`n    size: $size`npath: $name`nsha512: $sha`nreleaseDate: '$date'`n"
[IO.File]::WriteAllText((Join-Path $dist 'latest.yml'), $yml)
Write-Host "Hazır: $setup ($size bayt)"
