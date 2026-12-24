# Opens a PDF in the real window, takes screenshots and closes it again. Fails if the window
# doesn't come up, stops responding or doesn't exit cleanly.
#
#   ./scripts/test-window.ps1 -Exe ./target/x86_64-pc-windows-msvc/release/zpdf.exe -Shots shots
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Shots)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
New-Item -ItemType Directory -Force -Path $Shots | Out-Null

function Save-Screen([string]$Name) {
  $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = [Drawing.Bitmap]::new($b.Width, $b.Height)
  $g = [Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
  $bmp.Save((Join-Path (Resolve-Path $Shots) "$Name.png"))
  $g.Dispose(); $bmp.Dispose()
}

$pdf = Join-Path (Split-Path -Parent $PSScriptRoot) 'tests/fixtures/form.pdf'
foreach ($theme in 'light', 'dark') {
  $env:ZPDF_THEME = $theme
  $p = Start-Process -FilePath $Exe -ArgumentList "`"$pdf`"" -PassThru
  $null = $p.Handle
  foreach ($i in 1..60) { $p.Refresh(); if ($p.MainWindowTitle -like '*form.pdf*' -or $p.HasExited) { break }; Start-Sleep -Milliseconds 250 }
  if ($p.HasExited) { throw "zPDF exited with code $($p.ExitCode)" }
  if ($p.MainWindowTitle -notlike '*form.pdf*') { throw "unexpected window title '$($p.MainWindowTitle)'" }
  Start-Sleep -Milliseconds 1200
  Save-Screen "$theme-document"
  [Windows.Forms.SendKeys]::SendWait('{F1}')
  Start-Sleep -Milliseconds 500
  Save-Screen "$theme-shortcuts"
  [Windows.Forms.SendKeys]::SendWait('{ESC}')
  $p.Refresh()
  if (-not $p.Responding) { throw 'zPDF stopped responding' }
  $null = $p.CloseMainWindow()
  if (-not $p.WaitForExit(10000)) { $p.Kill(); throw 'zPDF did not close' }
  if ($p.ExitCode -ne 0) { throw "zPDF exited with code $($p.ExitCode)" }
  "ok: $theme"
}
