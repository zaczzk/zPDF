# dist

Binaries are not kept in this repository. Download them from
[GitHub Releases](https://github.com/zaczzk/zPDF/releases/latest), where each release is built by
GitHub Actions from its `vX.Y.Z` tag:

- **`zPDF-Setup.exe`**: the installer for every PC (x64 and ARM64). Running a newer one upgrades in
  place. If a *newer* version is already installed, it asks before going back.
- **`zPDF-x64.zip` / `zPDF-arm64.zip`**: portable. Unzip the whole archive and run `zPDF.exe` from
  that folder; `pdfium.dll` must stay beside it.
- **`SHA256SUMS.txt`**: the checksum of each file.

See the [main README](../README.md) for installing, silent installs and checking a download.
