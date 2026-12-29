# Rusty Delta

![Rusty Delta](docs/images/banner.svg)

[Download for Windows](https://github.com/rusty-win-tools/Delta/releases/latest)

Delta is a read-only, side-by-side comparison tool. Drop two files or two folders, use the file and folder buttons, or launch `Delta.exe "left path" "right path"`. Use **Compare** after editing paths. The two inputs may have different names.

## Read the results

- **Folders:** Delta walks both trees, including hidden files and empty folders. It matches exact, case-sensitive relative paths, then compares file sizes and BLAKE3 hashes of the full primary data streams. A folder row describes that folder's existence and type, **not** equality of all its children. Select it to show the child paths. Renames appear as separate paths.
- **Inspect:** Click a file for an aligned preview. Right-click a row or pane header to copy a path or full digest. Hover for details. A one-sided file is compared against an absent side. File/folder conflicts and **Skipped** entries are shown explicitly. Re-run the comparison if the files change.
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

Use ordinary drive-letter paths. Parent traversal, device paths, UNC paths and reparse points such as junctions, symbolic links and some cloud placeholders are not followed. Skipped or locked items are **unknown**, not a match. Comparisons are snapshots, not continuous monitoring. The directory limit is 200,000 distinct paths and 128 levels. Previews are rechecked against the scanned file hash before display.

Text previews are limited to 4 MiB and 100,000 lines per side. Documents and images have a 32 MiB input limit. Document XML is capped at 12 MiB and 300,000 nodes. The combined image canvas is limited to 8192 pixels per side and 16,777,216 pixels. Binary or oversized inputs can be inspected as a hex preview of the first 64 KiB. File system timestamps, permissions and alternate streams are not compared.

Delta does not modify either input, keep a comparison history, upload data or use telemetry. The shared shell stores appearance preferences and a session lock in `%LOCALAPPDATA%\Delta`. Clipboard actions are explicit.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and a Windows SDK including the resource compiler. Run `.\release.ps1` for a native release, or `cargo test --locked` for tests. Fixtures are created and cleaned up under the checkout's `target` directory. Key dependencies are the vendored `pulse_ui` (egui/eframe), `rfd`, `blake3`, `similar`, `image`, `zip`, `roxmltree` and Windows APIs. No Office installation, other Rusty app or background service is required.
