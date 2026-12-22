<div align="center">

<img src="assets/logo.png" width="128" height="128" alt="zPDF Logo" />

# zPDF

**View, fill in, edit, redact and print PDFs on Windows 11 and 10. Small, fast and private.**

### [Download for Windows](https://github.com/zaczzk/zPDF/releases/latest)

</div>

---

## Install

1. Open the [latest release](https://github.com/zaczzk/zPDF/releases/latest) and download **`zPDF-Setup.exe`**. The same file works on every Windows 11 PC, and on 64-bit Windows 10 from version 1809.
2. Run it. It installs for your account only and needs no administrator password.
3. If a blue **Windows protected your PC** window appears, that is because zPDF isn't code-signed yet, so Windows doesn't recognise it. If you downloaded it from the page above, choose **More info**, then **Run anyway**.
4. To open PDFs in zPDF when you double-click them, choose **Set as default** in zPDF. Windows Settings opens; pick zPDF there next to `.pdf`.

To remove it, go to Settings → Apps → Installed apps → zPDF → Uninstall. Your PDFs are not touched.

Can't install programs on this PC? Take the portable zip: `zPDF-x64.zip` for most PCs, `zPDF-arm64.zip` for Snapdragon PCs. Extract the whole folder and run `zPDF.exe` in it.

---

## What it does

* **Opens PDFs quickly** and renders pages in tiles, only what's on screen, so zooming and scrolling stay responsive. A low-resolution preview appears instantly while sharp tiles fill in.
* **Edits text in place**: click a text run with the Edit tool (`T`), or click empty space to add new text. If the run's font lacks a character you type, zPDF sets that run in a similar Windows font and tells you. Text that needs right-to-left or joined shaping (Arabic, Hebrew, Hindi…) is refused rather than written wrongly.
* **Fills forms**: click into AcroForm fields and type. Copy, paste, undo and multi-line fields work as you'd expect. While a field has focus, keys go to the field, never to tool shortcuts.
* **Highlights** selected text as real, removable PDF highlight annotations.
* **Stamps** vector checkmarks (`V`) and crosses (`X`).
* **Inserts images**: from a file, the clipboard (`Ctrl+V`), or by dropping an image onto the window. Position and resize with the 8-handle gizmo (corners keep the aspect ratio; hold `Shift` to stretch).
* **Redacts**: drag a box. Text and annotations touching it are deleted, and image pixels inside it are overwritten in the saved file, not just covered. Form fields in the box lose their value everywhere it is stored, and hidden copies of the page (thumbnails, screen-reader text, editing data of other programs) go too. Choose *Blackout* or *Erase* by right-clicking the Redact button. Limitations: whole text runs are removed, so check the result before sharing. Some pages can't be rewritten exactly, for example with justified text, gradients or CMYK colours. A redacted page like that becomes a picture, and a text edit that changes the rest of the page is shown to you first, so you can take it back. The document's title, properties, bookmarks and attached files aren't changed.
* **Manages pages**: drag thumbnails to reorder, rotate, delete, insert blank pages or pages from another PDF, and save a range of pages (such as `1-3, 5`) as a new PDF. Right-click a page or thumbnail.
* **Finds text**: `Ctrl+F` with live highlights; `Enter` / `Shift+Enter` / `F3` to step through. Long documents are searched in the background, nearest pages first.
* **Follows links and bookmarks**: click internal links to jump (`Alt+←` goes back); web links ask before opening in your browser. The sidebar's *Outline* tab lists the document's bookmarks and highlights the section you're in.
* **Selects text naturally**: drag in reading order, double-click a word, triple-click a line.
* **Opens password-protected PDFs** with an inline password prompt.
* **Prints**: `Ctrl+P` through the standard Windows print dialog. Pages turn to suit the paper; `Esc` cancels.
* **Fits in**: follows the Windows light/dark setting and High Contrast, uses a dark title bar in dark mode, is per-monitor DPI aware, remembers your window position, lists recent files on the start screen, and reopens each recent file at the page and zoom you left it at.
* **Undo everything**: `Ctrl+Z` / `Ctrl+Y` across all edits. Undoing back to the last save clears the "unsaved" marker.
* **Saves safely**: documents are read into memory, and saving writes a temporary file and renames it over the original, so a crash mid-save can't corrupt the file. It asks first if another program changed the file, or if saving would break a digital signature.
* **Keeps unsaved work**: if zPDF, Windows or the power fails, it offers to restore your changes next time. The recovery copy stays on your PC and is deleted once you save or discard.

## What it never does

* No subscriptions, ads, telemetry, analytics, or network calls.
* No nag screens. It offers once to become your default PDF app; "No thanks" is remembered.
* No external crates: `Cargo.toml` has zero dependencies. Rendering uses Google's [PDFium](https://pdfium.googlesource.com/pdfium/) (`pdfium.dll`, shipped alongside the exe).

---

## Shortcuts

| Key | Action |
| :--- | :--- |
| `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` | Open / Save / Save as |
| `F10` (or `Alt`) / `F1` | Menu with every command / keyboard shortcuts |
| `Ctrl+P` / `Ctrl+W` | Print / close the document |
| `Ctrl+Z` / `Ctrl+Y` (or `Ctrl+Shift+Z`) | Undo / Redo |
| `Ctrl+F`, `F3` / `Shift+F3` | Find, next / previous match |
| `Ctrl+G` (or click the page box) | Go to page |
| `Alt+←` | Back to where you were before following a link |
| `Ctrl+C` / `Ctrl+V` | Copy selected text / paste an image |
| `H` `S` `T` `M` | Hand, Select text, Edit text, Highlight |
| `V` / `X` | Checkmark / cross stamp tool |
| `R` / `Shift+R`, `Del` | Rotate page clockwise / counter-clockwise, delete page |
| `Ctrl+Shift+↑` / `Ctrl+Shift+↓` | Move the page up / down |
| `Ctrl` + wheel, `Ctrl +` / `Ctrl −` | Zoom (anchored at the cursor when using the wheel) |
| `Ctrl+0` / `Ctrl+1` / `Ctrl+2` | Actual size / Fit width / Fit page (fit modes follow window resizes) |
| Arrows, `Space`, `PageUp`/`PageDown`, `Home`/`End` | Scroll (`Shift`+wheel scrolls sideways) |
| `F9` (or `Ctrl+B`) | Toggle page thumbnails |
| `Enter` / `Esc` | Commit / cancel the current text edit or image placement |

Hover any toolbar button for its name and shortcut.

---

## Command line and administration

```powershell
.\zpdf.exe sample.pdf     # open a file
.\zpdf.exe --register     # register as a PDF handler for your account, then offer Default Apps settings
.\zpdf.exe --unregister   # remove zPDF's file-association registry entries (files are untouched)
.\zpdf.exe --self-test    # load pdfium.dll, create, render and save a test document
```

Windows decides the default PDF app itself. zPDF registers as a candidate and opens *Settings → Default apps*; it never edits the protected `UserChoice` keys.

Install or upgrade silently, for the current user (use `/ALLUSERS` from an elevated prompt for everyone):

```powershell
.\zPDF-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER
```

Every release lists the SHA-256 checksum of each file in `SHA256SUMS.txt`. Compare it with:

```powershell
Get-FileHash .\zPDF-Setup.exe
```

---

## Building

```powershell
rustup target add x86_64-pc-windows-msvc      # or aarch64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
cargo test --release
```

`build.rs` compiles `resources.rc` (icon, version info, manifest) with `rc.exe` (MSVC) or `llvm-windres`/`windres` (GNU/LLVM-MinGW targets); the version comes from `Cargo.toml`. `zpdf.exe` and the engine tests need `pdfium.dll`: `./scripts/get-pdfium.ps1 -Arch x64` (PowerShell 7) downloads the pinned build, checks its SHA-256 and puts it in the repository root. Without it the engine test is skipped, except in CI, where it must run.

Every pull request goes through the same pipeline as a release (`.github/workflows/build.yml`): tests on x64 and ARM64 Windows, a check of the real window with screenshots, and an install, run and uninstall of the actual installer on both. Pushing a tag `v<version in Cargo.toml>` publishes a release. It also produces a winget manifest, ready to submit.

### Layout

| Path | What |
| :--- | :--- |
| `src/pdfium.rs` | PDFium bindings: documents, pages, text, objects, annotations, forms |
| `src/editor.rs` | Text edits, stamps, images, highlights, redaction, undo history |
| `src/scrub.rs` | Removes hidden copies of redacted content from the saved file |
| `src/inflate.rs` | Decompresses page content, so that clean-up can see what each page draws |
| `src/fonts.rs` | Finds Windows fonts for text a PDF's own font can't show |
| `src/wic_decoder.rs` | Image decoding (Windows Imaging Component) and clipboard |
| `src/default_app.rs` | File-association registration |
| `src/gui/` | The Win32 interface: state, layout, tiled renderer, painting, input, commands, recovery |
| `scripts/` | PDFium download, installer and window checks, winget manifest |

---

## License

MIT, see [LICENSE](LICENSE). PDFium and the libraries in it have their own licences, which are installed in the `licenses` folder.
