# Downloads the pinned PDFium build, checks its SHA-256 and unpacks pdfium.dll with its licences.
#
#   ./scripts/get-pdfium.ps1 -Arch x64               # into the repository root, for cargo test/run
#   ./scripts/get-pdfium.ps1 -Arch arm64 -Out stage  # anywhere else
#
# Binaries come from bblanchon/pdfium-binaries, pinned by tag AND archive hash (GitHub's asset
# digests for that release). To update, change the tag and both hashes together: a mismatch stops
# the build, so a renderer nobody checked is never shipped.
param(
  [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
  [string]$Out = (Split-Path -Parent $PSScriptRoot)
)
$ErrorActionPreference = 'Stop'

$tag = 'chromium/8125'
$sha256 = @{
  x64   = '9a964261760cff52570aabf038ab346d3a5034dd8b30d0d5fe8861235d356b8b'
  arm64 = 'd394ba61991fb53f4d87f70988035f337d9e73f2bd2c3c1b966df8c43fcabb05'
}

$work = Join-Path ([IO.Path]::GetTempPath()) "zpdf-pdfium-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $work | Out-Null
try {
  $tgz = Join-Path $work 'pdfium.tgz'
  $url = "https://github.com/bblanchon/pdfium-binaries/releases/download/$($tag -replace '/', '%2F')/pdfium-win-$Arch.tgz"
  $ProgressPreference = 'SilentlyContinue' # the progress bar slows large downloads down
  Invoke-WebRequest -Uri $url -OutFile $tgz -MaximumRetryCount 4 -RetryIntervalSec 5
  $actual = (Get-FileHash $tgz -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actual -ne $sha256[$Arch]) { throw "pdfium-win-$Arch.tgz SHA-256 mismatch: expected $($sha256[$Arch]), got $actual" }

  Push-Location $work
  try { tar -xzf pdfium.tgz } finally { Pop-Location }
  if ($LASTEXITCODE -ne 0) { throw 'could not unpack the PDFium archive' }

  New-Item -ItemType Directory -Force -Path (Join-Path $Out 'licenses') | Out-Null
  Copy-Item (Join-Path $work 'bin/pdfium.dll') $Out
  Copy-Item (Join-Path $work 'licenses/*') (Join-Path $Out 'licenses')
  # The licence of the packaging itself; PDFium's own is licenses/pdfium.txt.
  Copy-Item (Join-Path $work 'LICENSE') (Join-Path $Out 'licenses/pdfium-binaries.txt')
  "PDFium $tag ($Arch): SHA-256 verified"
}
finally {
  Remove-Item -Recurse -Force $work
}
