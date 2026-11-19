# Native typography: FreeType, HarfBuzz and Tiger Type

TigerOS now has a real userspace text stack: scalable font loading, Unicode
shaping, glyph rasterization and composited text in a native TigerGlass window.
The implementation uses the genuine FreeType 2.7.1 and HarfBuzz 1.4.1 sources
already present in the Firefox 52.9esr tree. It is not a bitmap font API wrapped
in new names, and it is not a host-rendered screenshot.

The first consumer is `fontdemo` (window title **Tiger Type**), a normal C
program at Ring 3. It opens its own GUI window through the existing graphical
syscalls, loads fonts from `/usr/share/fonts/tiger`, and links the two static
libraries. The second is the real **Tiger Notes** application, built as
`tiger-notes-text` with the `shaped-notes` feature: it loads JetBrains Mono
through the VFS, shapes each editor row, and composites the glyphs into its own
client surface. The product `tiger-notes` binary keeps the compact bitmap path
because the native archives do not fit the 128 MiB product boot budget. The
kernel does not parse fonts and no privileged font parser was added.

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
| Font fallback | PARTIAL | Per-line face selection by first code point and missing-glyph test; no per-cluster fallback chain |
| Bidirectional paragraph layout | MISSING | HarfBuzz shapes an RTL run but does not reorder a mixed-direction paragraph |
| Line breaking / grapheme segmentation | MISSING | The demo uses explicit lines and ASCII/UTF-8 runs |
| Fontconfig-style discovery | PARTIAL | Fixed system directory and filename-derived family/style; no cache or aliases |
| Integration into a Rust desktop app | WORKING, GUEST-VERIFIED (feature-gated) | `tiger-notes-text` is the real Notes app with `shaped-notes`; `notes-text`: 11/11 checks, 67 shaped glyphs, 27 FreeType misses and 51 text rows in a captured editor |
| Product Rust desktop app | NOT SHIPPED | The native archives exceed the 128 MiB product boot budget; product `tiger-notes` remains bitmap |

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
cargo xtask notes-text   # 1024 MiB shaped Notes fixture + 11-check gate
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
Latin face. This is deliberately smaller than a Fontconfig replacement: there
is no font cache, alias table, style matcher or application-level font service
yet. A future browser integration needs a real enumeration API and per-cluster
fallback.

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
1024`. It boots a 1024 MiB fixture with the JetBrains Mono face, a five-line
UTF-8 typography document and `tiger-notes-text` as the startup app. The
desktop also opens its Terminal, so the gate raises Notes by clicking its title
bar and asserts that Notes is the last focused window before the capture, then
counts light pixels only inside the Notes client rectangle. Evidence is in
`build/notes-text/notes-text.png` / `.ppm`, `serial.log` and the 11-check
verdict. The final debug run shaped 67 glyphs in the first row, rasterised 27
of them through FreeType and found ink on 51 editor rows; the fixture initramfs
is 3,480 KiB and the program is 1,351,640 bytes. Neither is part of the product
image.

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

The editor keeps its exact monospace grid: HarfBuzz shapes the row, but each
glyph is placed in the cell belonging to its cluster. Caret placement, hit
testing and selection are unchanged because they still operate on the same
8 px character cells. Arabic joining, `rlig`, kerning and GPOS marks are shaped
by the engine, but a mixed Arabic/Latin row is not bidi-reordered.

The feature is deliberately not in the product image. The shaped debug ELF is
1,351,640 bytes and its fixture initramfs is 3,480 KiB; the 128 MiB product
boot has a 2,800 KiB module budget and keeps `tiger-notes` bitmap-only. Other
Rust apps also remain on the `fontdue` path. A shared userspace text service
would let multiple apps and a future Gecko reuse one face/glyph cache without
putting font parsing in the kernel.

### Loader page alignment

The first shaped boot failed in `spawn_path` with `invalid ELF64 executable`.
The guest parser rejected the writable LOAD segment because it began at
`0x548c00`, not on a page: the C++ archives contributed orphan
`.gcc_except_table.*` sections after `.rodata`, and `.tdata` then started only
64-byte aligned. `userspace/linker.ld` now starts `.tdata` on a 4096-byte
boundary and discards `.gcc_except_table*` together with the already-discarded
`.eh_frame*` (TigerOS userspace does not unwind through these frames). Normal
Rust binaries boot unchanged; the shaped fixture and the typography gate were
re-run after the fix.

## Gecko implications

This closes the "no scalable font library" half of GRF-004 and provides a real
shaping path. It does not close the browser text gap:

* Gecko needs ICU for Unicode properties, collation and locale data; ICU is
  still missing.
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

* No bidi paragraph reordering; RTL runs are shaped individually.
* No automatic line breaking, justification or grapheme segmentation.
* No variable-font axes, color fonts, bitmap strikes or WOFF/gzip PCF.
* No per-cluster fallback or font matching by weight/style; the demo picks a
  face for a run by coverage.
* The Notes integration is feature-gated and absent from the product image;
  product Notes keeps its bitmap path. One font face and one cell width are
  used, with no per-cluster fallback or bidi reordering.
* The shaped Notes fixture includes the font and native archives in a separate
  1024 MiB image; neither is part of the 128 MiB product initramfs.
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

And for the Notes integration:

```text
cargo xtask notes-text --tcg --mem 1024
...
TigerOS shaped Notes suite: PASS
checks=11 failures=0
```
