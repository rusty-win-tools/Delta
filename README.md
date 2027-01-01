<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Delta: Compare folders, documents and images"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Delta</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Delta/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Delta/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Delta/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Delta/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#review-a-working-set">Review a working set</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#limits-and-privacy">Privacy</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Delta/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Delta compares versions without syncing, replacing or deleting them. Drop two or three files or folders, use the picker buttons, or launch `Delta.exe "left path" "right path" ["third path"]`. Use **Compare** after editing paths. Use files at every location or folders at every location. The roots can have different names.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Delta/releases/latest/download/Delta-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Delta/releases/latest/download/Delta-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Delta/releases/latest/download/Delta-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Delta/releases/latest/download/Delta-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Delta** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Delta.exe`. Keep `rusty-delta-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Delta.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Delta-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Delta/releases/latest/download/SHA256SUMS.txt) from the same release.

## Review a working set

1. Choose a local folder for **Left**, a trusted mapped drive or UNC folder such as `\\server\share\specs` for **Right**, and **+ Third location** for a locally synced folder. These labels do not imply priority. Use Windows to connect to the share first.
2. Review the relative paths, sizes and short content fingerprints. **Changed** (two inputs), **Conflict** (three) and **Type conflict** mean readable copies disagree. Two matching copies do not make the third wrong. **No right**, for example, means matching left and third copies and no right copy. There is no saved ancestor, deletion inference, clock comparison or automatic winner.
3. Filter by conflicts, missing copies, one location only, unknowns or the difference between a particular pair. Path search works within the filter. In **Inspect**, switch between the three pair buttons to see exactly which versions agree and compare their contents. **Reviewed** removes a path from **To review**, not from disk. Marks last until paths change or you rescan.
4. **Unknown** means a location or item could not be verified, not an absent or identical copy. Unknowns propagate below inaccessible folders. A disagreement between two readable files is still a conflict if the third is unknown; the counts can overlap. Check the reason, reconnect or make online-only files available on this device, then press **F5**.

## Read the results

- **Folders:** Delta walks the trees, including hidden files and empty folders. It matches exact, case-sensitive relative paths, then compares file sizes and BLAKE3 hashes of the full primary data streams. A folder row describes that folder's existence and type, **not** equality of all its children. Select it to show the child paths. Renames appear as separate paths.
- **Inspect:** Click a file for an aligned preview. Right-click a row or pane header to copy a path or full digest. Hover for details. A one-sided file is compared against an absent side. Re-run the comparison if the files change.
- **Text:** UTF-8 with or without a BOM, and BOM-marked UTF-16 LE/BE. Shading marks changed lines; stronger shading marks the span between common prefixes and suffixes. Differing LF/CRLF endings and an absent final newline are labeled. Scroll both panes together, use the column slider for long lines, or right-click to copy the displayed line. Tabs display as four spaces. The alignment algorithm can use coarser blocks on difficult inputs.
- **Documents:** DOCX, DOCM and ODT are read as ZIP/XML packages, not launched in Office. Delta compares extracted body text, including paragraphs and common breaks. It does not execute macros, follow relationships, or render page layout, styles, images, headers, comments or tracked edits as a word processor would. Legacy DOC, PDF and encrypted packages are not supported as text.
- **Images:** PNG, JPEG, BMP, ICO, GIF and WebP use the decoded still/first frame, converted to 8-bit RGBA and aligned at top left. **Highlight** tints differing pixels. **Overlay** adjusts the right image's opacity over the left. **Changes** isolates the mask. A missing pixel differs from a transparent one. Adjacent changed 16×16 tiles form navigation regions. Drag to pan, zoom with the buttons, or double-click to fit. Counts use the full decoded canvas; display textures may be reduced to fit the GPU (maximum 4096 pixels per side).

The status compares file bytes, not just the visible preview. Different encodings, metadata inside a document or image file, or changes outside a preview can give **Changed** with no visible differences.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+O / Ctrl+Shift+O | Choose a left / right file |
| Ctrl+Enter or F5 | Compare again |
| Ctrl+F | Filter folder results |
| F7 / Shift+F7 | Next / previous changed block or image region |
| Alt+Right / Alt+Left | Next / previous changed file in the current filter |
| Esc / Ctrl+B | Back from Inspect / toggle the sidebar |

## Limits and privacy

Use drive-letter or UNC file paths. Windows may authenticate and read data over the network for locations you supply; only choose trusted shares. Delta requests no recall and skips offline/recall-marked items. Locally available Windows cloud-tagged items are allowed. Other reparse points (including junctions and symbolic links), parent traversal and device names are not followed. Sync provider behavior varies. Cancel is checked between filesystem calls and read chunks, not while Windows waits for a share. Scans are not atomic snapshots or monitoring. The directory limit is 200,000 distinct paths and 128 levels. Previews are rechecked against the scanned file hash before display.

Text previews are limited to 4 MiB and 100,000 lines per side. Documents and images have a 32 MiB input limit. Document XML is capped at 12 MiB and 300,000 nodes. The combined image canvas is limited to 8192 pixels per side and 16,777,216 pixels. Binary or oversized inputs can be inspected as a hex preview of the first 64 KiB. File system timestamps, permissions and alternate streams are not compared.

Delta does not modify inputs, keep a comparison history, upload data or use telemetry. The shared shell stores appearance preferences and a session lock in `%LOCALAPPDATA%\Rusty\Delta.WinUI`. Clipboard actions are explicit.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Delta.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyDelta.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Delta.exe` in the build output. Keep `rusty-delta-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and a Windows SDK including the resource compiler. Run `.\release.ps1` for a native release, or `cargo test --locked` for tests. Fixtures are created and cleaned up under the checkout's `target` directory. Key dependencies are the vendored `pulse_ui` (egui/eframe), `rfd`, `blake3`, `similar`, `image`, `zip`, `roxmltree` and Windows APIs. No Office installation, other Rusty app or background service is required.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
