# Installs zPDF for the current user the way winget or an administrator would (silently), checks
# the result, and uninstalls it again. Used by CI on real Windows machines.
#
#   ./scripts/test-installer.ps1 -Setup ./zPDF-Setup.exe -Version 1.2.3
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

$dir = Join-Path ([IO.Path]::GetTempPath()) 'zPDF install test'
$classes = 'HKCU:\Software\Classes'

function Invoke-Program([string]$File, [string[]]$Arguments) {
  $p = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru
  $null = $p.Handle # keeps ExitCode readable after exit
  if (-not $p.WaitForExit(120000)) { $p.Kill(); throw "$File did not finish" }
  if ($p.ExitCode -ne 0) { throw "$File $Arguments failed with exit code $($p.ExitCode)" }
}
function Assert([bool]$Ok, [string]$What) { if (-not $Ok) { throw "FAILED: $What" }; "ok: $What" }

$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=`"$dir`"", "/LOG=`"$env:TEMP\zpdf-setup.log`""
foreach ($round in 'install', 'install over itself') {
  "--- $round"
  Invoke-Program (Resolve-Path $Setup) $silent
  $exe = Join-Path $dir 'zpdf.exe'
  Assert (Test-Path $exe) 'zpdf.exe is there'
  Assert ((Get-Item $exe).VersionInfo.ProductVersion -eq $Version) "it is version $Version"
  Assert ((Get-ChildItem (Join-Path $dir 'licenses')).Count -gt 5) 'third-party licences are there'
  # Loads pdfium.dll too, so this fails if the wrong processor's files were installed.
  Invoke-Program $exe @('--self-test')
  'ok: self-test'
  $command = (Get-Item "$classes\zPDF.Document\shell\open\command").GetValue('')
  Assert ($command -eq "`"$exe`" `"%1`"") 'PDF files can be opened with it'
  Assert ((Get-Item "$classes\.pdf\OpenWithProgids").Property -contains 'zPDF.Document') 'it is listed under Open with'
}

'--- uninstall'
Invoke-Program (Join-Path $dir 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
# The uninstaller hands over to a copy of itself in the temp folder.
foreach ($i in 1..60) { if (-not (Test-Path $dir)) { break }; Start-Sleep -Milliseconds 500 }
Assert (-not (Test-Path $dir)) 'the program folder is gone'
Assert (-not (Test-Path "$classes\zPDF.Document")) 'the file type registration is gone'
