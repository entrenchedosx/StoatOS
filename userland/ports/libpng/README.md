# libpng (as vendored by Firefox) for TigerOS

This is the PNG library from the **Firefox source tree**, not a reimplementation.

| | |
| --- | --- |
| Source | `media/libpng` in the Firefox 52.9.0esr source tree (`build/ext/firefox-52.9.0esr/`) |
| Upstream | libpng 1.6.26 plus Mozilla's APNG patch (`png.h`: `1.6.26+apng`) |
| Licence | libpng licence (`LICENSE` in the upstream directory) |
| Modified TigerOS files | none |

The source is not vendored into this repository: it is part of the Firefox tree
that the Mozilla work already fetched. `cargo xtask libpng` compiles it, and
`cargo xtask firefox-runtime` boots a guest that runs it.

## What TigerOS-specific work exists

None in the library. The port consists of build flags and a guest test:

* `PNG_ARM_NEON_OPT` and `PNG_INTEL_SSE_OPT` are left at the values Mozilla's
  own `pnglibconf.h` chooses unless its `MOZ_PNG_USE_*` switches are defined, so
  the portable C sources are compiled and no intrinsics are used.
* `FT_CONFIG_OPTION_USE_PNG=1` selects the sequential-read configuration that
  the vendored `pnglibconf.h` already provides for FreeType consumers. Firefox's
  own build uses the progressive reader, for which `png_read_info`/`png_read_image`
  are not declared. This is a configuration switch inside the unmodified header,
  not a source change.
* The library is linked against the TigerOS zlib port (`libz.a`), so the image
  codec exercises two third-party libraries in one address space.
* `userland/programs/rt-png.c` is the guest test: it writes a real RGB PNG,
  re-reads and compares every pixel, then requires libpng's own `setjmp` error
  path to refuse a truncated file, a file with a corrupted IDAT chunk and a file
  with an invalid signature.

## Evidence

`cargo xtask firefox-runtime --tcg --mem 1024` runs `c-rt-png.elf` as an
unprivileged Ring 3 process and requires these guest lines:

```
rt: PASS png-write-file
rt: PASS png-signature
rt: PASS png-read-header
rt: PASS png-pixels-exact
rt: PASS png-reopen-pixels
rt: PASS png-truncated-refused
rt: PASS png-corrupt-idat-refused
rt: PASS png-invalid-signature-refused
```

## Limits

* Only the sequential API is exercised; Firefox's progressive/APNG paths are
  compiled but not tested here.
* No SIMD path is built, and no Gecko image-decoding integration exists.
* This does not make Firefox able to display PNG images: it proves the library
  builds and performs real encode/decode work inside TigerOS.
