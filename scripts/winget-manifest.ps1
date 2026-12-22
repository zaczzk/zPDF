# Writes the three winget manifest files for a released installer. Submit the resulting folder to
# https://github.com/microsoft/winget-pkgs (under manifests/z/zaczzk/zPDF/<version>) to make
# `winget install zaczzk.zPDF` work.
#
#   ./scripts/winget-manifest.ps1 -Setup ./zPDF-Setup.exe -Version 1.2.3 -Out winget
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'

$id = 'zaczzk.zPDF'
$repo = 'https://github.com/zaczzk/zPDF'
$url = "$repo/releases/download/v$Version/zPDF-Setup.exe"
$sha = (Get-FileHash $Setup -Algorithm SHA256).Hash
$dir = New-Item -ItemType Directory -Force -Path (Join-Path $Out $Version)

function Write-Manifest([string]$Suffix, [string]$Type, [string]$Body) {
  $text = "# yaml-language-server: `$schema=https://aka.ms/winget-manifest.$Type.1.6.0.schema.json`n`nPackageIdentifier: $id`nPackageVersion: $Version`n$Body`nManifestType: $Type`nManifestVersion: 1.6.0`n"
  [IO.File]::WriteAllText((Join-Path $dir "$id$Suffix.yaml"), ($text -replace "`r`n", "`n"))
}

Write-Manifest '' 'version' 'DefaultLocale: en-US'
Write-Manifest '.installer' 'installer' @"
MinimumOSVersion: 10.0.17763.0
InstallerType: inno
Scope: user
InstallerSwitches:
  Custom: /CURRENTUSER
UpgradeBehavior: install
ProductCode: '{5C883A7E-873B-492F-A9F7-41E26AE2E651}_is1'
FileExtensions:
- pdf
Installers:
- Architecture: x64
  InstallerUrl: $url
  InstallerSha256: $sha
- Architecture: arm64
  InstallerUrl: $url
  InstallerSha256: $sha
"@
Write-Manifest '.locale.en-US' 'defaultLocale' @"
PackageLocale: en-US
Publisher: zaczzk
PublisherUrl: https://github.com/zaczzk
PublisherSupportUrl: $repo/issues
PackageName: zPDF
PackageUrl: $repo
License: MIT
LicenseUrl: $repo/blob/main/LICENSE
ShortDescription: Fast, small, private PDF viewer and editor
Description: View, fill in, edit, redact, reorder and print PDFs. No ads, no account, no telemetry; documents never leave the computer.
Tags:
- pdf
- pdf-editor
- pdf-viewer
"@
"winget manifest for $id $Version in $dir"
