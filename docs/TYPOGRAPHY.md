# Native typography: FreeType, HarfBuzz and Tiger Type

TigerOS now has a real userspace text stack: scalable font loading, Unicode
shaping, glyph rasterization and composited text in a native TigerGlass window.
The implementation uses the genuine FreeType 2.7.1 and HarfBuzz 1.4.1 sources
already present in the Firefox 52.9esr tree. It is not a bitmap font API wrapped
in new names, and it is not a host-rendered screenshot.

Phase 29 turns that prototype into a reusable userspace engine. `fontdemo`
(window title **Tiger Type**) remains the direct C consumer. It and the real
**Tiger Notes** application (`tiger-notes-text`) now share `libtigertext.a`:
face loading, script and direction runs, ICU bidi reordering, per-cluster font
fallback, HarfBuzz shaping, FreeType rasterization, the glyph cache and editor
layout all live in one archive. `crates/tiger-text` is the safe Rust wrapper.
Notes loads JetBrains Mono and Noto Naskh through the VFS, shapes and
bidi-orders each row, and composites the glyphs into its own client surface.
The product `tiger-notes` binary keeps the compact bitmap path because the
native archives do not fit the 128 MiB product boot budget; the shaped app is
installable from a `.tapp` package instead. The kernel does not parse fonts and
no privileged font parser was added.

## Status

| Capability | Status | Evidence |
| --- | --- | --- |
| Real FreeType 2.7.1 in the guest | GUEST-VERIFIED | `typography`: `freetype-version`, `font-load`, `glyph-map`, `font-metrics`, `glyph-raster` |
| Real HarfBuzz 1.4.1 in the guest | GUEST-VERIFIED | `typography`: `harfbuzz-version`, `arabic-joining`, `arabic-ligature`, `kerning`, `opentype-feature` |
| TrueType/OpenType outlines | GUEST-VERIFIED | Inter and Noto Naskh `.ttf` faces rasterized at 13–72 px |
| Anti-aliased grayscale output | GUEST-VERIFIED | `glyph-raster`; QEMU framebuffer inspected |
| Arabic contextual shaping and required ligatures | GUEST-VERIFIED | Noto Naskh `init`/`medi`/`fina` and `rlig`; host HarfBuzz cross-check |
| GPOS mark positioning | GUEST-VERIFIED | `arabic-marks`, `combining-mark`; marks have zero advance and non-zero offsets |
| Kerning and discretionary OpenType features | GUEST-VERIFIED | `kerning` (AV narrower than A+V); `dlig` turns `!?` into U+203D |
| Bounded glyph cache | GUEST-VERIFIED | `glyph-cache`; 512 entries / 2 MiB, LRU eviction |
| Malformed/truncated fonts fail safely | GUEST-VERIFIED | `malformed-font`: truncation, 64-byte prefix and 48 deterministic mutations |
| Font fallback | WORKING, GUEST-VERIFIED | Multi-face chain selects a covering face per cluster; `text-suite`: `fallback-arabic`, `fallback-mixed-script`, `font-absence`; Notes loads two faces and reports `missing=0` |
| Bidirectional paragraph layout | WORKING, GUEST-VERIFIED | ICU 58.2 `ubidi` computes UAX #9 levels and L2 visual order; `bidi-mixed` has 4 runs, levels 0–2; `bidi-rtl-visual`, `bidi-digits`, `bidi-ltr-visual-tail`; Notes logs `base=1 max_level=2 runs=5` |
| Caret, hit-testing and selection over shaped clusters | WORKING, GUEST-VERIFIED | `caret-roundtrip` returns every cluster start; `caret-ends`, `visual-map`, `grapheme-cluster`, `ligature-cluster`; Notes maps each glyph to its visual cluster cell |
| Line breaking / grapheme segmentation | MISSING | The engine lays out explicit lines; caret stops use cluster boundaries, but there is no UAX #14 line breaker |
| Fontconfig-style discovery | PARTIAL | Fixed system directory and filename-derived family/style; no cache or aliases |
| Integration into a Rust desktop app | WORKING, GUEST-VERIFIED (feature-gated) | `tiger-notes-text` is the real Notes app with `shaped-notes`; `notes-text`: 14/14 checks, 67 glyphs in the first row, a bidi row with 59 glyphs/5 runs, and 75 rows with text ink in the capture |
| Product Rust desktop app | NOT SHIPPED | The native archives exceed the 128 MiB product boot budget; product `tiger-notes` remains bitmap |
| Reusable shared text library | WORKING, GUEST-VERIFIED | `libtigertext.a` (286 KiB, 11 objects) behind `userland/text/tiger_text.h`; used by the native suite, the shaped fixture and the packaged app; no IPC service and no kernel font parser |
| Installable shaped Notes package | BUILT AND VALIDATED, NOT GUEST-INSTALLED | `cargo xtask text-package`: `tiger.notes.text-1.0.0.tapp`, 1,941 KiB, 4 files (ELF + fonts under `share/`), executable 1,466,328 bytes |
| Release size guard | PASS, MEASURED | `app-sizes --release` (fat LTO, stripped): `tiger-terminal` 385 KiB, next largest app 289 KiB; the Terminal ceiling now records that measurement so the guard still catches whole-desktop links |

This advances Firefox requirement **GRF-004** from *bitmap text only* to
*partial real text stack*. It does **not** make Firefox or Gecko runnable; ICU,
full bidi/layout, platform font enumeration and Gecko's graphics adapters remain
missing.

## Build

Both libraries are built by `xtask` from the repository's Firefox tree:

```text
cargo xtask freetype     # libfreetype.a, 14 objects
cargo xtask harfbuzz     # libharfbuzz.a, 35 objects including UCDN
cargo xtask fontdemo     # builds the demo, reports its size
cargo xtask typography   # 1024 MiB QEMU fixture + 26-check screenshot gate
cargo xtask notes-text   # 1024 MiB shaped Notes fixture + 14-check gate
cargo xtask text-suite   # native 512 MiB fixture, 25 engine checks
cargo xtask text-package # build/validate the installable .tapp
cargo xtask app-sizes --release  # measure every executable against the guard
```

`libfreetype.a` is built with `FT2_BUILD_LIBRARY` and generated
`ftmodule.h`/`ftoption.h` headers. The selected modules are the TrueType and CFF
drivers, SFNT, PS aux/names/hinter, autofit and the smooth and raster1
renderers. Type 1, CID, Type 42, BDF, PCF, PFR, Windows FNT and WOFF/gzip PCF are
not built. In particular, `FT_CONFIG_OPTION_USE_ZLIB` is deliberately disabled,
so this port has no zlib dependency and does not claim WOFF support.

HarfBuzz is compiled as C++ with `HAVE_OT=1`, `HAVE_FALLBACK=1`,
`HAVE_UCDN=1`, `HAVE_FREETYPE=1` and `HB_NO_MT=1`. UCDN supplies Unicode general
categories, combining classes and scripts; it is fetched per file from the
HarfBuzz 1.4.1 tag and each file is checked against its SHA-256 before use.
Windows, macOS, GLib, ICU, Graphite2 and Uniscribe back ends and upstream test
programs are excluded. `HB_NO_MT` is intentional: a shaping buffer belongs to
one caller, and the demo is a single-threaded application.

The binaries are linked statically; no dynamic loader or new kernel ABI is
involved. `fontdemo` runs with a 512 KiB stack, the loader's maximum.
`tiger-notes-text` uses the same userspace linker script and a syscall-backed
page allocator in the C bridge for FreeType/HarfBuzz heap requests.

## Font discovery

`fontdemo` scans `/usr/share/fonts/tiger` (bounded to 8 faces and 16 MiB per
file). The current system resources are:

* `Inter-Regular.ttf` and `Inter-SemiBold.ttf` — Latin UI/test faces.
* `NotoNaskhArabic-Regular.ttf` — Arabic contextual forms, `rlig`, harakat and
  GPOS anchors.

The face's family/style is derived from the filename (`Inter-Regular` etc.).
A face is preferred for a run when it contains the run's first Unicode code
point, and a missing-glyph test covers a code point that is absent from the
Latin face. This is deliberately smaller than a Fontconfig replacement: there is no font cache, alias table, style matcher or application-level font
service yet. The shared engine now falls back per cluster across the loaded
faces; a browser integration still needs a real enumeration and style-matching
API.

Fonts stay on disk in the image; the product initramfs does not bundle the
test faces. The typography gate builds a separate 1024 MiB fixture and adds the
faces only to that fixture's `/usr/share/fonts/tiger` resources. The 128 MiB
product boot and its font bitmap tables are unchanged.

## Text pipeline

`fontdemo.c` implements a small, explicit stack:

1. Read the font file with bounded `open`/`fstat`/`read`; reject non-files and
   files above 16 MiB.
2. `FT_Init_FreeType`, `FT_New_Memory_Face`, `FT_Set_Pixel_Sizes`.
3. Decode strict UTF-8 into code points. Invalid sequences become U+FFFD while
   preserving the following bytes, and the decoder never reads past the input.
4. Create a HarfBuzz buffer, add code points, set direction/script/language and
   the pixel scale, optionally add an OpenType feature string, then `hb_shape`.
5. Read glyph ids, advances and offsets from HarfBuzz.
6. Load and render each glyph through FreeType's smooth renderer, cache the
   grayscale bitmap, and composite it into the window's ARGB canvas.
7. Present the canvas in 48-row tiles (184,320 bytes each, below the existing
   256 KiB `MAX_TRANSFER_BYTES` limit) through GUI syscall 18.

The public `hb_ft` bridge is used for the face, and `hb_ot_font_set_funcs` is
called so OpenType advances and extents are available to GPOS. The demo does
not access FreeType/HarfBuzz internals or reimplement GSUB/GPOS.

Measurements use the shaped advances, not a bitmap-font width table. The demo
draws the Arabic line twice: once with `draw=0` to measure, then right-aligned
with `draw=1`.

## What the guest checks

`fontdemo` prints one `fontdemo: PASS|FAIL <name>` line and a final
`fontdemo: SUMMARY checks=18 fail=0`. The graphical gate requires every check
plus `SUMMARY fail=0` and no kernel panic. The 18 checks are:

```text
freetype-version  harfbuzz-version  font-load       glyph-map
font-metrics      glyph-raster      arabic-joining  arabic-ligature
arabic-marks      kerning           combining-mark  opentype-feature
invalid-utf8      malformed-font    glyph-cache     pixel-output
window-create     window-present
```

The harness adds eight checks: five framebuffer/composition checks (window
created, 1280x800 framebuffer, non-blank composition, light text inside the
client area, accent inside the client area) plus three log checks (no failed
guest checks, zero-failure summary, no kernel panic), for 26 total checks. The client-area checks exclude the title bar, dock and
wallpaper, so a blank client surface cannot pass on chrome pixels.

### Shaping expectations

The assertions were cross-checked against a current HarfBuzz host build and the
fonts' actual tables:

* `سلم` produces three glyphs, at least two of which differ from the isolated
  cmap glyphs (`init`/`medi`/`fina` contextual joining).
* `لا` produces two `.rlig` glyphs — Noto Naskh represents the required
  lam-alef ligature as a contextual pair, not one glyph. Shaping with `-rlig`
  produces the ordinary `.fina`/`.init` pair; the test requires both glyph ids
  to change.
* `مُ` produces a zero-advance damma with a non-zero GPOS offset. RTL output
  order is searched rather than assumed.
* `AV` is narrower than the sum of `A` and `V` advances.
* `q` + U+0301 produces two glyphs: `q` and a zero-advance acute with a
  non-zero GPOS offset. `e` + U+0301 is composed by Inter's `ccmp` into one
  `eacute` glyph; that composition is not used as the mark-positioning proof.
* Inter's `dlig` maps `!?` to one U+203D interrobang glyph; without the feature
  it is two glyphs (`exclam`, `question`). This is a genuine discretionary
  OpenType feature, not a fake feature toggle.

Arabic is shaped as an RTL run. HarfBuzz is not a bidi paragraph engine: this
demo does not claim mixed-direction reordering, line breaking or grapheme
segmentation.

## Glyph cache

The cache is a fixed array of 512 entries with a 2 MiB bitmap budget. Keys are
face index, pixel size and glyph id; the rasterization mode is fixed to
FreeType's normal grayscale mode for this demo. Entries store a heap bitmap,
bitmap dimensions, left/top bearings and the 26.6 advance. Allocation failure
is a cache miss, not a crash. Insertion evicts the least-recently-used entry
until both the entry count and byte budget fit; a single glyph larger than the
budget is rejected.

The final guest run reported 892 hits, 259 misses, 0 evictions and 36,162 bytes
of cached bitmaps. The built archives are 732,256 bytes (`libfreetype.a`),
974,588 bytes (`libharfbuzz.a`) and 1,035,808 bytes (`fontdemo.elf`). The cache cannot outlive the faces: the demo frees every
cached bitmap before `FT_Done_Face`, then frees face data, then
`FT_Done_FreeType`. It does not keep pointers into a freed face.

## Font security boundary

Fonts are untrusted input. This phase adds:

* bounded file reads (16 MiB per face) and a face-count cap;
* strict UTF-8 decoding with a bounded output array;
* `FT_New_Memory_Face` errors are treated as load failure;
* truncation at 100 bytes and a 64-byte prefix both fail;
* 48 deterministic mutations of the table directory and outline data are
  loaded, sized, rasterized and freed; the program must return for every one;
* FreeType and HarfBuzz parse only in the user process; the kernel's GUI copy
  path remains a bounds-checked byte copy, not a font parser;
* cache memory and raster dimensions are bounded before allocation;
* every face, HarfBuzz font, buffer and cache bitmap is released on the normal
  path.

These are deterministic negative tests, not a coverage-guided fuzzer. Host-side
fuzzing of FreeType/HarfBuzz with a sanitizer build is still desirable and is
not claimed here.

## Graphical evidence

`cargo xtask typography --tcg --mem 1024` boots the real desktop, starts
`fontdemo` as a trusted startup application, captures the actual QEMU
framebuffer with QMP `screendump`, and writes:

* `build/typography/fontdemo.png` / `.ppm` — the captured framebuffer;
* `build/typography/serial.log` — guest output and kernel log;
* `build/typography/verdict.txt` — 26/26 result.

The captured window shows the Latin heading and body, kerning, the composed
`é`, connected Arabic with harakat, a right-aligned Arabic line, and the
lam-alef `rlig` pair at 72 px. The window title is chrome; the text is the
guest's own ARGB surface copied by the compositor, not a host rendering.

The Notes integration has its own gate, `cargo xtask notes-text --tcg --mem
1024`. It boots a 1024 MiB fixture with both faces, a UTF-8 typography document
(including an Arabic paragraph) and `tiger-notes-text` as the startup app. The
desktop also opens its Terminal, so the gate raises Notes by clicking its title
bar — retrying if the startup Terminal attaches late — and asserts that Notes
is the last focused window before the capture, then counts light pixels only
inside the Notes client rectangle. Evidence is in
`build/notes-text/notes-text.png` / `.ppm`, `serial.log` and the 14-check
verdict. The final debug run shaped 67 glyphs in the first row, resolved the
Arabic paragraph to `base=1 max_level=2 runs=5 glyphs=59 clusters=57 missing=0`,
and found ink on 75 editor rows; the fixture initramfs is 3,757 KiB and the
program is 1,466,328 bytes. Neither is part of the product image.

## Application integration

`tiger-notes-text` is the same `tiger-client-apps` Notes code, compiled with
the `shaped-notes` feature. `userland/programs/tiger_text.c` is a small C ABI
over FreeType/HarfBuzz (engine create, version and metrics, row shaping,
compositing, cache statistics, destroy); `crates/tiger-text` is the safe Rust
wrapper; `Canvas::raw_canvas()` exposes the Notes ARGB surface only when
`tiger-gfx/shaped-text` is enabled. The kernel-side Notes code loads
`/usr/share/fonts/tiger/JetBrainsMono-Regular.ttf` through the VFS, shapes a
row at 13 px, and composites each glyph. A one-shot log line records the engine
versions and glyph/miss counts; if the engine or font cannot be loaded, Notes
falls back to its existing bitmap path and logs `shaped text unavailable`.

The editor keeps its exact monospace grid, but each cluster's glyphs are
placed in the cluster's **visual** cell. ICU levels and L2 order decide that
cell; the paragraph base direction comes from the first strong character. Caret
positions, hit testing and selection map through the shape data instead of
assuming visual order equals logical order: `Layout` exposes `caret_x`,
`index_at_x`, `visual_to_logical`, `logical_to_visual` and `cluster_end`, and
the C engine backs them with the same runs that produced the glyphs. Arabic
joining, `rlig`, kerning and GPOS marks are shaped by HarfBuzz; fallback picks
Noto Naskh for Arabic clusters and JetBrains Mono for Latin ones.

The feature is deliberately not in the product image. The shaped debug ELF is
1,466,328 bytes and its fixture initramfs is 3,757 KiB; the 128 MiB product
boot has a 2,800 KiB module budget and keeps `tiger-notes` bitmap-only. The
installable route is the `.tapp`, which carries the executable and fonts under
`share/`, and it is now **GUEST-VERIFIED** as an installed application:
`cargo xtask notes-package --tcg --mem 1024` installs the real package through
the package manager, launches it by name, opens the package's own
`share/typography.txt` (145 bytes, 7 rows) with the shaped engine, edits, saves
413 bytes back into the package directory, closes, restarts, reopens the saved
document byte-for-byte, and uninstalls — 29 checks, 0 failures, with four
framebuffer screenshots under `build/notes-package/screenshots/`. The packaged
document path is a fallback in `tiger_notes_text.rs`: when
`/usr/share/tiger/typography.txt` is absent, the application reads
`PACKAGE/share/typography.txt` from its own install directory. Other Rust apps
remain on the `fontdue` path; the shared archive is the reuse point for a
future app or Gecko, without putting font parsing in the kernel.

### Loader page alignment

The first shaped boot failed in `spawn_path` with `invalid ELF64 executable`.
The guest parser rejected the writable LOAD segment because it began at
`0x548c00`, not on a page: the C++ archives contributed orphan
`.gcc_except_table.*` sections after `.rodata`, and `.tdata` then started only
64-byte aligned. `userspace/linker.ld` now starts `.tdata` on a 4096-byte
boundary and keeps `.gcc_except_table*` inside `.rodata` (they are read-only
LSDA data). Discarding `.eh_frame*` is scoped to the Rust image; native C/C++
links through `userland/linker.ld` keep both `.eh_frame` and LSDA, so exception
unwinding is unchanged.

The same audit found that `-z stack-size=524288` had never reached the loader:
`userspace/linker.ld` emitted no `PT_GNU_STACK`, so the loader used its 64 KiB
default. The shaped Notes crash (`status=142`, stack near `0x7ffffffc03c0`, at
the `memset` in `tt_engine_shape`) was stack exhaustion, not a font bug. The
script now declares `PT_GNU_STACK FLAGS(6)`, so the existing 512 KiB maximum
takes effect, and the engine's ~500 KiB shaping scratch lives in a per-engine
heap buffer rather than on the stack.

## Gecko implications

This closes the "no scalable font library" half of GRF-004 and provides a real
shaping path. It does not close the browser text gap:

* Gecko needs the wider ICU API for Unicode properties, collation and locale
  data; only ICU 58's bidi subset is compiled, from the Firefox tree.
* Gecko needs full bidi (ICU or FriBidi), line breaking, grapheme clusters,
  font fallback across scripts and platform font enumeration.
* Gecko needs a graphics surface/layer adapter, not just a tiled ARGB present.
* Gecko's font backend expects a platform font list and file references; the
  fixed directory and filename-derived family are only a starting point.
* FreeType 2.7.1 and HarfBuzz 1.4.1 are the versions in the Firefox 52.9esr
  tree. A later Gecko may require newer APIs; the build isolation makes an
  upgrade possible without touching the kernel.

No Gecko or Firefox execution is claimed. `docs/FIREFOX_REQUIREMENTS.md`
records the exact matrix status.

## Known limitations

* No automatic line breaking or justification (UAX #14); lines are explicit.
* Bidi covers levels and L2 reordering, not bracket-pair resolution beyond what
  ICU 58's `ubidi` provides, and no full ICU collation/locale data is present.
* No variable-font axes, color fonts, bitmap strikes or WOFF/gzip PCF.
* Fallback follows face order and coverage; there is no fontconfig alias table,
  weight matching or style cache.
* The Notes integration is feature-gated and absent from the product image;
  product Notes keeps its bitmap path. Fonts are still system resources rather
  than a per-user font service.
* The shaped Notes fixture includes the fonts and native archives in a separate
  1024 MiB image; neither is part of the 128 MiB product initramfs. The `.tapp`
  package was built and validated but not installed and launched in a guest.
* Two applications use the shared archive (the C demo and shaped Notes); the
  second desktop-app integration was not implemented.
* The demo uses a fixed 960x600 client area so the desktop work area cannot
  clamp and resize it after the first present. A general app must handle resize
  events and present with the actual client size.
* The demo's startup presentation is retried after window attachment; this is a
  workaround for the asynchronous attach protocol, not a new GUI guarantee.

## Reproduce

```text
cargo xtask typography --tcg --mem 1024
```

Expected final lines:

```text
fontdemo: SUMMARY checks=18 fail=0
TigerOS typography suite: PASS
checks=26 failures=0
```

And for the Notes integration, engine suite and package:

```text
cargo xtask notes-text --tcg --mem 1024
...
TigerOS shaped Notes suite: PASS
checks=14 failures=0

cargo xtask text-suite --tcg --mem 512
tt: SUMMARY checks=25 fail=0

cargo xtask text-package
packaged Tiger Notes (Text) 1.0.0: 1941 KiB, 4 files
```
