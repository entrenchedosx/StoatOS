# StoatOS desktop readiness

Current release: **3.1.0**.

This is the working record for the everyday-desktop usability mission. It is a
status document, not a feature catalogue: a row is only marked **VERIFIED** when
a named QEMU gate exercises the real workflow and its result is retained.

Status vocabulary:

* **VERIFIED** — exercised end to end in a QEMU guest by the named gate.
* **FUNCTIONAL** — implemented and used, but the named path is only host-tested
  or has not been re-run on the final tree.
* **PARTIAL** — a real foundation exists and a stated part is missing.
* **MISSING** — no implementation.
* **BLOCKED** — requires a design decision, hardware or a prerequisite that is
  not present.
* **NOT CLAIMED** — deliberately outside this pass; no placeholder is shipped.

Physical-hardware behaviour is unverified. All evidence below is QEMU/OVMF with
TCG. Nothing in this document is a compatibility guarantee.

## What is genuinely usable now

| Area | Status | What a person can do | Evidence / limit |
| --- | --- | --- | --- |
| StoatGlass desktop | VERIFIED | Boot to a desktop, use the launcher, taskbar, dock, desktop icons, window focus, drag, resize, snapping, minimising/maximising, Alt+Tab and notifications | `cargo xtask ux`, `interactions`, `smoke02`; no multiple monitors or HiDPI |
| Terminal | VERIFIED | Run programs, use pipes, redirection, variables, history, completion and shell lists | `cargo xtask ux`; no job control or tty line discipline |
| Files — browsing | VERIFIED | Browse Home, Desktop, Documents, Computer, temporary files, system files, programs; breadcrumbs, history, location entry, filter/search, sorting, multiple selection, preview and properties; picture rows paint a decoded 28 x 22 thumbnail; real tabs keep independent folder, selection, scroll and history; the sidebar lists the kernel's actual mounts | `cargo xtask ux` T0–T9 and the V0 thumbnail checks (414 checks, 0 failed, run `debug-tcg-1024m-ux-disk128m-run11`), `interactions`; no modification-time column; no removable-media mount/unmount |
| Files — tabs | VERIFIED | Open, switch, close and reopen up to eight tabs per window. Each tab owns its folder, selection, scroll offset and back/forward stacks. Keyboard Ctrl+T / Ctrl+W / Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+Shift+T and the visible +, close and reopen controls all drive the same state | `cargo xtask ux` T2–T9; last tab cannot be closed (use the window button); closed-tab history is per window, not persisted across a restart |
| Files — mounted file systems | VERIFIED | The File systems section is rebuilt from `/sys/mounts`, labels each readable name and shows the real path; clicking a row navigates through the normal VFS path code. Entries whose root cannot be listed are omitted; no drive is fabricated | `cargo xtask ux` T0–T1; QEMU mounts root (`ramfs`), `/home` (`stoat-cow-v2`) and `/sys` (`sysfs`); no removable media is present in this VM; F5 rescans, there is no hot-plug event or unmount action |
| Files — transfer | VERIFIED | Copy, cut, paste, duplicate, drag between Files windows (including a fast one-move drag), and recover copied/cut items from the system clipboard | `interactions` (116/116), `ux`; no desktop-shortcut-to-Files drop |
| Files — safety | VERIFIED | Delete moves to Trash; Ctrl+Z restores the last move; Trash lists removed items, restores them without overwriting, and can be emptied only after confirmation | `cargo xtask ux` (414 checks, 0 failed, run `debug-tcg-1024m-ux-disk128m-run11`) and `files` host tests (3/3); see below |
| Files — ZIP archives | VERIFIED | Open a `.zip` through its association, list its entries, extract to a chosen folder, create a new `.zip` from a selection, edit an extracted document, round-trip it, and move the archive through Trash | `cargo xtask ux` H1–H10; `cargo test -p stoat-vfs zip --lib` (9/9); stored-only creation, bounded reader, no encryption/ZIP64; see below |
| Image Viewer | VERIFIED | Double-click a PNG, JPEG or BMP in Files, launch Image Viewer from the launcher/search, or run `image <path>` in the Terminal. The unprivileged Ring 3 viewer decodes the real file bytes through the user VFS, fits the source with its aspect ratio, supports 100% and real zoom, previous/next in the same folder, shows the filename plus decoded dimensions in the window title, and can make a baseline JPEG the desktop wallpaper. Corrupt or unsupported files produce an in-window error | `cargo xtask ux` V0–V8 and the Set-wallpaper path (414 checks, 0 failed, run `debug-tcg-1024m-ux-disk128m-run11`); framebuffer samples of the PNG/BMP quadrants and a real 32x24 JPEG's quadrants; no EXIF/pan; see below |
| PDF Reader | VERIFIED | Double-click a `.pdf` in Files or launch PDF Reader from the launcher/search. The unprivileged viewer parses the document from disk, renders text, vector paths and embedded JPEG/Flate images into a real page surface, supports next/previous/first/last, scrolling, Fit/100%/real zoom (each zoom re-renders), and reports malformed/encrypted/unsupported content in-window | `cargo xtask ux` P0–P10 in 414 checks, 0 failed (run `debug-tcg-1024m-ux-disk128m-run11`); page 1/2 framebuffer mismatch 123,170 pixels, zoom mismatch 157,648, embedded JPEG pixel and malformed/encrypted errors asserted; see below |
| StoatSheet | VERIFIED | Open the spreadsheet from the launcher or double-click a `.csv` in Files. Enter text, numbers and real formulas (`=SUM`, `=AVERAGE`, `=MIN`, `=MAX`, cell references, `+ - * /` and parentheses); dependent cells recalculate as a referenced cell is edited. Rectangular ranges, row/column insert and delete, Save/Save As/Open through the native picker and an overwrite guard are provided. Out-of-range, circular, divide-by-zero, non-numeric and malformed formulas become visible cell errors and never crash the desktop | `cargo xtask ux` W0–W9 in 414 checks, 0 failed (run `debug-tcg-1024m-ux-disk128m-run11`); framebuffer crop changes from `15` to `24` after editing B2, a 95-byte CSV is read back through the VFS, and a Files double-click restores the values; see below |
| Notes | VERIFIED | Edit, select, undo/redo, save/open through the native picker, discard guard, reopen exact bytes after a power cycle | `smoke02`, `ux`, `productivity` |
| Apps / StoatPKG | VERIFIED | Browse ready packages, inspect publisher/signature/size/permissions, install, upgrade, uninstall, keep app data unless purged, launch from launcher/dock, survive reboot | `cargo xtask apps` (68/68), `pkgflow`, `diskfull`; no per-app capabilities |
| Browser | VERIFIED (last recorded) | Render HTML/CSS, run the bounded JavaScript subset, HTTPS with certificate validation, PNG/JPEG/GIF and CSS background images, forms, cookies/storage, tabs and bookmarks | `cargo xtask browser` 385 checks, 0 failed on 10 December 2026 (run 121); not re-run on this tree; own engine, not Firefox/Chromium |
| Settings | VERIFIED (subset) | Light/dark appearance, accent, ten wallpapers (nine built-in styles plus **Your picture** once a baseline JPEG has been set through the Image Viewer), 12/24-hour clock, pointer speed, glass tier, reduce motion and desktop icons apply live and persist | `smoke02` (154/154), wallpaper picker and Set-wallpaper checks in `ux` 414/414; other pages are listed as missing below |
| Processes / System Information | VERIFIED | See live processes, end a program, read kernel/memory/storage/network/device facts | `smoke02`, `ux`; no invented CPU percentage |
| Calculator, Help, Code | FUNCTIONAL | Calculator arithmetic, in-system help, C editing/building/running through the installed developer tools | No dedicated final-tree guest gate for Calculator/Help; Code is not asserted by an editing gate |
| StoatWin | PARTIAL | Double-click compatible `.exe` files and run the implemented Win32/PE subset | `STOATWIN_COMPATIBILITY.md`, `c-stoatwin`; no CRT, process creation or general Win32 |
| Installer | PARTIAL | Write a complete Desktop or Security image to a blank SATA disk after two confirmations, verify every written sector and reboot the installed system | Tested only on disposable QEMU disks; no custom partitioning, recovery environment, update channel or physical-hardware validation |

## This pass: real PDF reading and JPEG images

PDF Reader is the `pdf:` mode of the existing unprivileged `stoat-image` Ring 3
executable, selected by the kernel's launch argument exactly as Notes selects
`sheet:`. It has protocol identity `PDF_VIEWER = 14`, its own window and its own
process, and shares the viewer runtime, VFS facade, font pixels and JPEG decoder
already in the boot image. `stoat_util::assoc` maps `.pdf` to
`Handler::PdfViewer`; Files' Enter/double-click, the Terminal's `open` command
and the Super launcher all reach the same application. `.jpg` and `.jpeg` now
map to `Handler::ImageViewer` instead of `Unsupported`.

The parser reads the document bytes from `/home` through `crate::fs`. It scans
objects (including Flate-compressed object streams and PNG/TIFF predictors),
walks the page tree, resolves inherited resources, and executes a bounded
content stream. Supported drawing includes text with simple Type1/TrueType/Type3
fonts and WinAnsi/Standard encodings, filled and stroked paths, rectangles and
Bezier curves, RGB/gray/CMYK colour, and XObject images compressed with
`DCTDecode` or Flate. JPEG decoding is the same baseline decoder used by the
Image Viewer. Encryption, invalid catalogs/pages, rotated pages and oversized
streams/surfaces fail with a message; composite/CID fonts, inline images,
transparency groups, patterns and unsupported colour spaces are not invented:
the page is still drawn and the specific unsupported feature is named in a
warning strip and in the status line.

Fit computes a new page surface from the MediaBox and available viewport;
`+`/`-` change the scale and re-rasterise (not stretch the previous bitmap),
`1` is 100%, `0` returns to fit, Left/Right/PageUp/PageDown and Home/End change
pages, Up/Down and the wheel scroll a page taller than the viewport, and Alt+F4
closes the process through the ordinary window manager. The title carries the
filename and `page/total`.

### PDF and JPEG acceptance and evidence

The UX image seeds the real 2,199-byte `stoat.pdf`, a 43-byte malformed file, a
208-byte encrypted file and a 672-byte composite-font file under
`/home/stoat/Documents/pdfs`, plus a real 887-byte baseline JPEG (32x24, 4:2:0)
in Pictures. They are ordinary user files on the guest disk, not framebuffer
patterns. `cargo xtask ux` P0 launches PDF Reader by searching `pdf` in the
launcher; P2 double-clicks `stoat.pdf`, asserts the Files association log, the
`pdf: opened ... pages=2` parse, the Ring 3 process and window title, and samples
the rendered page at four points: white background, red block, blue triangle and
the embedded JPEG (actual framebuffer `[19,181,26]`). P3 flips to page 2,
asserts the new title and a **123,170-pixel** framebuffer change, then samples
page 2's green block. P4 zooms twice, asserts the rendered surface grows from
`823x549` to `900x600`, and a **157,648-pixel** change against the fitted page.
P5 scrolls (`scroll=31`, the page's real maximum in that viewport) and returns
to fit (`823x549`). P6 exercises Home/End. P8 opens malformed and encrypted
documents and asserts the error text, the `pdf: error` log and a can't-display
window instead of a blank one. P9 opens the composite-font document, asserts
the page still renders and the warning names `composite/CID`. P7/P10 close the
reader and Files through the window manager.

The JPEG workflow V0b launches the empty Image Viewer from the launcher search,
and V6 double-clicks `photo.jpg`, asserts the real 32x24 decode,
the 4:3 fitted rectangle, and samples all four decoded quadrants. A second V6
step opens a malformed `.jpg` and asserts the visible unsupported-format error.
The screenshots are `04-16-image-photo-jpeg.png`, `04-17-pdf-page1.png`,
`04-18-pdf-page2.png` and `04-19-pdf-zoom.png`.

**Limits:** PDF support is a bounded reader, not a full PDF engine. No
encryption/decryption, interactive forms or annotations, JavaScript, linearised
streams beyond the object scan, LZW/ASCII85/RunLength streams, inline images,
JPEG 2000/JBIG2, transparency groups/soft masks, shadings/patterns, page
rotation, tagged/accessibility text or arbitrary embedded fonts. Text is drawn
with the nearest bundled bitmap face, so unusual font metrics may not match a
commercial renderer; text runs are positioned per glyph. JPEG is 8-bit baseline or
progressive (SOF0/SOF1/SOF2); arithmetic-coded, CMYK/Adobe-inverted and
EXIF-rotated JPEGs are refused rather than mis-rendered. PDF images are
limited to 4096 px per edge and 2,000,000 pixels; a page is limited to the same
surface bounds.

**Image budget at that pass:** the shared `stoat-image` ELF is **206,881 bytes
packed** (`bin/stoat-image.elf.z`) and the product initramfs was **2795 KiB**,
leaving **60 KiB** below the unchanged **2856 KiB** budget; the UX image
carrying the fixtures was **2838 KiB**. On the current tree the product
initramfs is **1,548 KiB** and the payload **4,611 KiB**. The size was reached by keeping one runtime copy
(no second PDF ELF), enabling lld identical-code folding and `opt-level = "z"`
for the shared userspace application crate, and removing no product application
or probe. The measured product/UX sizes are recorded in `BOOT_MEMORY.md`.

## Previous pass: unprivileged StoatSheet

StoatSheet is the spreadsheet mode of the existing unprivileged `stoat-notes`
Ring 3 executable, selected by the `sheet:` launch argument. It has its own
protocol identity `SHEET = 13` and its own window, but shares the application
runtime already present in the boot image. That is deliberate image
composition: a second ELF with the same widget, picker and dialog code packed to
151 KiB and would have pushed the initramfs over the existing 2856 KiB boot
budget. The Sheet code still runs in a normal user process with the same
capabilities as Notes and opens files only through `crate::fs`; no kernel screen
or privileged read path exists.

The grid is 200 rows by 26 columns. A bounded parser and evaluator handles
decimal numbers, unary signs, `+ - * /`, parentheses, A1-style references and
`SUM`/`AVERAGE`/`MIN`/`MAX` over rectangular ranges (up to 200x26 cells, 512
bytes per cell, 512 KiB per file and 32 nesting levels). Values are cached per
recalculation and a recursion mark makes cycles visible instead of hanging.
Errors are cells, not panics: `#REF!`, `#CIRC!`, `#DIV/0!`, `#VALUE!` and
`#ERROR!` are painted in the sheet. The CSV reader accepts quoted fields,
doubled quotes, embedded commas/newlines and a UTF-8 BOM; malformed input is
rejected with a status message. Save writes the displayed values (formulas are
saved as their results, which is the documented CSV meaning of this app) and
trailing empty cells are trimmed.

`stoat_util::assoc` maps `.csv` to `Handler::Sheet`; Files' Enter/double-click
and the launcher use the same application identity. `.tsv` remains text. Save
As onto an existing name requires the picker's second Enter, and Escape cancels
without opening or truncating the target. The close guard asks before discarding
unsaved edits.

### StoatSheet acceptance and evidence

`cargo xtask ux` opens Files at Home, launches StoatSheet by typing `sheet` into
the Super launcher, and fills a real table through cell clicks and keyboard
entry. It checks that D2 changes from `15` to `24` after B2 is edited, compares
the framebuffer crop of D2 before and after (hashes `0xd6ce...` to
`0x1512...`), and asserts every error class. Ctrl+S writes
`/home/stoat/sheet-budget.csv`; `c-cat ... | c-count` reports exactly
`bytes=95 lines=4`, and the direct `c-cat` shows the first row. The workflow
then opens Save As, chooses the pre-existing `sheet-keep.csv`, presses Enter to
arm the overwrite, presses Escape, and reads the unchanged `keep,42` bytes back.
It closes the sheet, refreshes Files, double-clicks the saved CSV, and asserts
the loaded D2/B2/D3/error values plus a zero-mismatch framebuffer comparison of
the value grid after restoring the window's original position. Evidence
screenshots are `04-13-sheet-formula-15.png`,
`04-14-sheet-formula-24.png` and `04-15-sheet-reopened.png`.

**Limits:** CSV saves results, not formula source; reopening a sheet therefore
shows the last calculated values as plain cells and the red error styling is not
preserved (the error text is preserved). There is no multi-sheet workbook, cell
formatting, charts, undo history, copy/paste of ranges, sorting, filtering, or
formula functions beyond the four listed. The grid is fixed at 200x26. No
external XLSX/ODS compatibility is claimed.

## Previous pass: unprivileged Image Viewer

The Image Viewer is a new `stoat-image` ELF in the existing Ring 3 application
framework, not a kernel-hosted screen. Its source is
`crates/stoat-client-apps/src/apps/image_viewer.rs`; the protocol identity is
`IMAGE_VIEWER = 12` (`External = 11` remains reserved for arbitrary clients).
It reads files with the same `crate::fs` user-VFS facade as Files and has no
kernel capability, broader filesystem permission or test-only read path.

The association is data-driven in `stoat_util::assoc`: `.png` and `.bmp` map to
`Handler::ImageViewer`, and `is_image_name` is the shared predicate. Files'
Enter/double-click handler and the Terminal's `image <path>` command both use
that decision. (The current pass added baseline JPEG to this same decoder and
association; the original PNG/BMP-only limit below is kept as history.) The
viewer decodes PNG through the browser's bounded decoder (8-bit non-interlaced,
4096 px edge, 2,000,000 pixels, 16 MiB compressed limit) and adds a bounded
uncompressed 24/32-bit BMP decoder. It rejects malformed headers, truncation,
unsupported formats and oversized files with a readable in-window message.

Fit preserves the source aspect ratio; `+`/`-` perform real zoom, `1` is
pixel-accurate 100%, `0` resets to fit, and Left/Right (also PageUp/PageDown)
navigate the same sorted user-VFS directory listing Files shows. The title
carries the filename and decoded dimensions and updates when navigation
changes it. All actions use ordinary desktop focus and window-manager routing.

### Image Viewer acceptance and evidence

The UX image seeds a real 8x8 RGBA PNG with red, green, blue and white
quadrants, a 4x4 24-bit BMP, a PNG-header file with no decodable pixels, and an
unsupported JPEG. `cargo xtask ux` finds them in Files, double-clicks the PNG,
checks the Ring 3 process and title, asserts framebuffer samples in all four
quadrants (within the documented liquid-glass opacity attenuation), exercises
zoom/100%/fit geometry, Right to the BMP, Left/Right recovery around the
corrupt PNG, and the readable corrupt title. The current pass follows the same
workflow with a real `photo.jpg` and a malformed JPEG. The screenshot evidence
is `04-10-image-alpha-fit.png`, `04-11-image-alpha-100.png`,
`04-12-image-beta-bmp.png` and `04-16-image-photo-jpeg.png`.

**Limits:** GIF, WebP, APNG, EXIF orientation, transparency compositing
checkerboard, panning beyond the window and image editing are not implemented.
JPEG accepts 8-bit baseline and progressive files (SOF0/SOF1/SOF2); arithmetic
and CMYK JPEGs are refused with an error. The source dimensions are shown but camera metadata is
not read. BMP is limited to uncompressed 24/32-bit files.

## File safety: recoverable deletion in Files

The previous Files workflow permanently removed the selection on the second
Delete press. That is an unacceptable default for an everyday file manager.
The new default is recoverable:

* **Delete outside Trash** shows a confirmation, then renames the item to
  `/home/stoat/.Trash/<name>`. A collision gets a unique name, so nothing is
  overwritten. The original path is written first to
  `/home/stoat/.Trash/.info/<name>`; a failed move removes that sidecar and
  leaves the source untouched.
* **Ctrl+Z** restores the most recent multi-item move. The original path is
  re-read from the sidecar, normalised, and accepted only when it is a writable
  user path outside Trash. The restore never overwrites a file that appeared
  while the item was away; it uses the existing unique-name rule instead.
* **Trash** is a sidebar place. Its `.info` metadata is hidden from the listing.
  Restore is available for selected items and Ctrl+Z works while viewing Trash.
  New files, rename, cut and paste are refused inside Trash so an untracked item
  cannot be created there.
* **Delete inside Trash** is permanent and requires a second confirmation.
  **Empty Trash** (Delete with no selection, or the context menu) also requires
  confirmation, removes items recursively, and cleans orphan metadata.
* **Limits:** Trash is on the persistent `/home` mount. Moving an item from the
  volatile `/tmp` mount fails cleanly (`rename` is cross-mount), leaving the item
  in place with an explanation; no copy-then-delete fallback is used because it
  would not be atomic. There is no automatic age-based purging and no per-user
  trash. The sidecar is ordinary user-readable data.

The same pass fixed a fast-drag edge in the window manager: a drag that crossed
the threshold and reached another window in one pointer move used to start the
kernel drag at the destination, leaving `drag_target` unset and releasing over
the desktop. The release point now resolves the destination window before the
drop, and `interactions` covers the resulting cross-window move and Ctrl-copy.

### Acceptance criteria and evidence

Host regressions in `stoat-client-apps` cover the decision boundary and the
untrusted restore metadata:

```
cargo test -p stoat-client-apps --lib files::tests
```

The QEMU workflow is `cargo xtask ux --tcg --mem 1024`, retained as
`build/desktop-tabs-ux5.log` (228 checks, 0 failed); the earlier archive-only
run is `build/desktop-archive-ux19.log` (201 checks, 0 failed). Its Files section
creates a file, moves it to Trash, checks it disappeared from Home, restores it
with Ctrl+Z, moves it again, opens Trash, restores it from the Trash page, then
moves a second file, empties Trash with two Delete presses and checks Home is
still usable. The second boot checks the restored file and the emptied Trash
survive a power cycle.

The final cross-window drag evidence is `build/desktop-tabs-interactions-final.log`
(116 checks, 0 failed). Retained evidence is named with the run under `build/`;
a run is not evidence unless it ends with `STATUS=0`.

## This pass: ZIP archives in Files

An archive is no longer a filename that opens a text view. The Files app now
opens a `.zip` association in a dedicated **Archive** window, lists the central
directory, and extracts through the ordinary user VFS. The same Files action
creates a real archive from a selection:

* `crates/stoat-vfs/src/zip.rs` is a bounded parser and writer. It reads stored
  and raw-DEFLATE members, verifies local and central headers, checks CRC-32,
  rejects duplicate names, encrypted entries, ZIP64, multi-disk archives and
  unknown compression methods with a plain explanation. It owns the file bytes
  for the lifetime of a window.
* The **Archive** window is opened by Files for `.zip` files and runs as the
  existing isolated `stoat-files` program, not a new privileged app or kernel
  feature. Its destination field, `Extract`, row selection and keyboard focus
  are real controls; a corrupt or unsupported archive shows an error instead of
  an empty list.
* Extraction is preflighted before the first write: unsafe paths (absolute,
  drive-prefixed, `..`, backslashes, empty components), duplicate entries,
  oversized members and totals, too many entries, corrupt data and CRC failures
  all refuse the whole archive. It never overwrites an existing file, never
  writes into `/`, `/bin` or Trash, and uses unique-name/collision rules only
  where the Files layer already does. A failed extraction leaves no partial
  destination folder.
* Files' **Create ZIP** action (`Ctrl+Shift+A`, context menu) names the archive,
  traverses the selected tree recursively, writes directory records and file
  contents, and reports a real success or failure. The new archive is then
  listed, can be opened, extracted and round-tripped. Creation is **stored-only**
  (no DEFLATE compression): the miniz DEFLATE encoder needs a 64 KiB stack frame
  that overflows the Ring 3 Files stack. Stored ZIPs are standard and readable by
  other tools; DEFLATE input is still read and CRC-verified.
* Deleting the archive uses the same Trash/undo path as any other file; the
  archive is not deleted permanently by the archive window.

### Archive acceptance and evidence

The QEMU workflow is `cargo xtask ux --tcg --mem 1024`, retained as
`build/desktop-archive-ux19.log` (201 checks, 0 failed) and the later
`build/desktop-tabs-ux5.log` (228 checks, 0 failed). H1 opens
`ux-archive.zip`, H2 extracts it into a new folder, H3 edits the extracted
`notes/hello.txt` and saves it, H4 creates `roundtrip.zip` from the selection,
H5 opens and extracts that archive, H6 trashes and restores it, H7 refuses the
traversal/oversized fixture with no escaped file, H8 refuses to overwrite an
existing file and proves its bytes are intact, H9 explains a truncated archive
without breaking Files, and H10 proves the extracted edit and created archive
survive a complete power cycle. The second boot also verifies the archive
window can still be opened from the persistent file. The serial console
contains the real `archive: opened`, `archive: extracted`,
`archive: extraction refused` and `archive: error` lines.

Host parser tests cover the format and security boundary:

```text
cargo test -p stoat-vfs zip --lib
```

Limits are deliberate: a 24 MiB archive, 8 MiB per member, 32 MiB total output,
4096 entries and 64 path components. Creation is stored-only; there is no
password/encryption support, ZIP64, multi-disk support, timestamps/permission
preservation or a standalone archive application. Thumbnail views remain
outside this pass.

## This pass: Files tabs and real mount browsing

Files previously had one view and a fixed seven-item Places list. It now has a
real tab strip and a File systems section whose source is the running kernel's
mount table. Both are ordinary Files state: no test-only code path and no new
kernel permission.

### Tabs

* **State ownership.** `TabState` stores the folder, filtered entries, primary
  selection, complete selection, scroll offset, back/forward stacks, sort and
  filter. The active view mirrors that snapshot while it is on screen; switching
  saves the live view first and then restores the other tab exactly. A switch
  cannot leave a half-typed path, open menu or destructive confirmation behind.
* **Controls.** `Ctrl+T` opens a tab at the current folder, `Ctrl+W` closes the
  active tab, `Ctrl+Tab` / `Ctrl+Shift+Tab` move forward/back, and
  `Ctrl+Shift+T` reopens the most recently closed tab. The tab labels, the `+`
  button, each non-final tab's close glyph and the reopen button are pointer
  targets too; a sole tab has no close glyph, and the reopen button appears
  only after a tab has been closed.
  At most eight tabs are open at once; the last tab cannot be closed (the window
  close button is the way out). The last 16 closed snapshots are retained.
* **Limits.** Tabs belong to one Files window and are not saved across a window
  close or a reboot. There is no drag-to-reorder, pinned tab or overflow menu.

### Mounted file systems

* The list is parsed from `/sys/mounts`, the text view of the kernel's mount
  table, through the same user VFS facade as every other Files read. Each row
  shows a readable name and its real path. A point is included only when the
  unprivileged process can actually list it; otherwise it is omitted rather
  than presented as a working drive.
* Clicking a row calls the same `navigate()` path as `Ctrl+L` and a typed path.
  F5 re-reads the mount table. There is no mount/unmount operation in Files and
  no hot-plug notification; the table is refreshed on F5 or a new window. The
  current VM has no removable media, so none is shown; that is the correct
  absence, not a disabled placeholder.
* Labels are presentation only. The kernel remains authoritative for mount
  points; Files receives no new capability and cannot mount anything.

### Tabs and mounts acceptance and evidence

`cargo xtask ux --tcg --mem 1024` (retained as
`build/desktop-tabs-ux5.log`, **228 checks, 0 failed**) drives the workflows
inside the guest:

* **T0** presses F5, reads the reported mount rows and requires exactly the real
  `ramfs` root, `stoat-cow-v2` `/home` and `sysfs` `/sys` entries.
* **T1** clicks each sidebar row with the pointer and matches the resulting VFS
  listing (`/` contains `bin`, `home`, `sys`; `/home` contains `stoat`; `/sys`
  contains `mounts`).
* **T2–T5** open a second tab, navigate it independently to Documents, select
  row 0 there, then switch back and require the first tab's selected row 61 and
  scroll offset 51 in the 62-row `/bin` listing. The log records both values.
* **T6–T7** close that second tab, reopen it, and require its Documents folder
  and selection to return; the first tab's scroll is checked again afterwards.
* **T8** gives each tab a different back stack and presses Alt+Left in each;
  each returns to its own previous folder.
* **T9** clicks a tab label, the visible `+`, the visible close glyph and the
  visible reopen button, asserting each real state transition.

Existing H1–H10 archive, Trash, persistence and file-safety checks continue to
pass in the same 228-check run. `cargo xtask interactions` (**116 checks, 0
failed**) still covers cross-window drag, clipboard, sorting, menus and Trash
with the tab strip present.

## Missing or incomplete everyday features

These are real gaps, not hidden by the implemented rows above.

| Mission area | Status | Missing part |
| --- | --- | --- |
| Files | PARTIAL | Modification-time column and sort (the VFS `DirEntry` has no timestamp), file-association editor, encrypted/ZIP64 archives, removable-media mount/unmount and hot-plug handling |
| Document and media apps | PARTIAL | Music/video player, calendar and screenshot utility are missing. StoatSheet covers light CSV spreadsheet work; the Image Viewer covers PNG, baseline/progressive JPEG and BMP; PDF Reader covers a bounded document subset; Notes/Code cover text; Files opens and creates ZIP archives. EXIF orientation, arithmetic/CMYK JPEG, panning and image editing are not implemented |
| Application Centre | PARTIAL | Discovery includes the signed repository on the writable volume and packages supplied to the image; there is no remote download, progress display or signed update feed. Install/remove/update of a supplied package is real |
| Settings | PARTIAL | Display mode/resolution, audio device and volume, networking, storage, users, accessibility, power management and a keyboard layout editor. Resolution remains a boot parameter; volume lives in the top bar |
| Accounts and onboarding | MISSING | No kernel-enforced users, login screen, initial account setup, language/timezone picker or welcome flow. The single `stoat` identity is not an account |
| Installer and recovery | BLOCKED | Destructive install, ESP/boot entries, rollback and recovery media remain disabled until a separately tested safety design exists |
| Updates | PARTIAL | Package upgrade is transactional for a supplied `.sapp`; there is no OS update channel, signature policy or rollback partition |
| Compatibility | PARTIAL | StoatWin implements a bounded subset; Firefox/Gecko and Chromium are blocked by documented port prerequisites |
| Developer tools | PARTIAL | Host-side SDK and installed StoatDev tooling exist; there is no complete on-device native toolchain for arbitrary third-party projects |
| Accessibility | PARTIAL | Keyboard focus order, reduce motion and readable glass exist; screen reader, magnifier, high-contrast theme and sticky keys do not |

## Security and permissions

Applications remain unprivileged Ring 3 processes. The browser's origin,
fetch/XHR, canvas-taint and sandbox rules, content-root confinement, the
`/dev/urandom` allowlist, TLS verification and origin-keyed storage are outside
this change and must remain enforced. Trash and ZIP parsing/extraction are
implemented by the unprivileged Files application through the ordinary
user-writable `/home` VFS policy; they grant no new kernel capability. Archive
input is untrusted: every path, size, count, CRC and compression method is
checked before a write, and extraction never follows an archive-supplied path
outside the chosen destination.

## Reproduce the claims

```text
cargo test -p stoat-vfs zip --lib
cargo test -p stoat-client-apps --lib
cargo xtask ux --tcg --mem 1024
cargo xtask interactions --tcg --mem 1024
cargo xtask browser --tcg --mem 1024
cargo xtask adversarial --tcg --mem 1024
cargo xtask bootlimit
```

Current-tree results (12 December 2026): `ux` **414 checks, 0 failed** (run
`debug-tcg-1024m-ux-disk128m-run11`, including the second boot), `apps` **68
checks, 0 failed**, and host `cargo xtask test` **875 passed, 0 failed** in 29
suites. `cargo xtask ux` includes the Files thumbnail logs (PNG, JPEG, corrupt
PNG), the Image Viewer Set-wallpaper path and the ten-card wallpaper picker. The
product initramfs is **1,548 KiB** against the unchanged **2,856 KiB** budget
(**1,308 KiB** headroom) with a **4,611 KiB** boot payload. `interactions`
(116/116), `browser` (316/316), `adversarial` (PASS) and `bootlimit` (7/7) are
the last recorded runs from an earlier tree; they were not re-run for the
desktop overhaul, so only the suites above are final-tree evidence. Their logs
remain under `build/` and the exact counts are recorded in
[VALIDATION.md](VALIDATION.md).

## Next priorities

1. Modification-time sorting once `DirEntry` carries a timestamp; the Files
   column, header and sort are the only missing part of that item now that
   picture rows paint decoded thumbnails.
2. Removable-media mount/unmount and hot-plug events. This is a multi-subsystem
   project, not one increment: the tree has one virtio-blk queue and one data
   volume, no USB mass-storage driver, no FAT or other foreign filesystem
   reader, no VFS unmount, and no PCI/ACPI hot-plug path.
3. JPEG EXIF orientation, and image panning at high zoom, now that baseline
   and progressive JPEG and PDF page rendering exist.
4. Settings pages only where a kernel or service interface exists; do not add
   controls that cannot change behaviour.
5. A remote, signed package catalogue with visible download progress and an
   explicit trust policy.
6. Multi-user identities and the installer/recovery design, which are the
   prerequisites for a genuinely shared general-purpose machine.
