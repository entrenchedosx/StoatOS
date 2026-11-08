# TigerOS 0.6 visual redesign — implementation record

Starting revision: ce5f1cd. This is a partial implementation of the requested 0.6 release, not a declaration that every requirement is complete.

## Working implementation

- Original generated coastline artwork, cached centre-fill wallpaper with fixed-point bilinear sampling. Original PNG retained. Runtime RGB565 asset is 800x450; applications embed only a 160x90 preview. No reference screenshot pixels or KDE branding used.
- Slim translucent top panel: TigerOS launcher, UTC date/time, clickable clock opening Settings. Session power controls remain in the functional launcher. No fabricated audio or networking indicators.
- Centred floating dock with original coloured vector icons, Files/Terminal launch shortcuts, separate per-window buttons, active indicator, existing minimise/restore and right-click window menu routing.
- Shared neutral slate palette, radius/spacing/material tokens used in shell, controls and window chrome. Inter and monospace fonts retain the existing real anti-aliased coverage renderer and fixed-point advances. Existing font licences remain under assets/fonts.
- Bounded opacity compositor operation, with host coverage for clipping and alpha. Normal windows blend at 246/255; Terminal uses 232/255. Maximised windows retain opaque fast copies. Existing corner masks, cached shadows, shared-memory ownership checks and damage rectangles remain.
- Files: wider Places sidebar with real Home/Desktop/Documents/Root/Temp/System/Applications navigation; readable list area; details panel deferred to wide windows; blue rounded row selection; coloured folder icons; separated column headers. Existing sorting, context menus and file operations retained.
- Settings: cached actual coastline preview. Notes, About and Processes inherit the palette, icons, shared controls and window materials. Processes has its own chart icon.
- Smoke02 captures an overlapping Files/Terminal release composition using real mouse gestures, then restores window geometry before continuing assertions. Legacy tests use logged dock geometry and the logged top-panel inset for maximised windows.

## Partial / not implemented

- Files remains a list/detail browser: no icon grid, graphical breadcrumb buttons or search field added. Existing keyboard history is preserved; no decorative forward/search controls added.
- Settings does not yet have the requested navigation sidebar. Notes, Processes and About have shared visual integration, not complete bespoke layout redesigns.
- Wallpaper supports the bundled Coast and existing procedural alternatives with persistent choice. Arbitrary user image import/decoding, wallpaper path preferences and fill-mode controls are not implemented.
- No blur-behind, animations, font kerning/weight changes, new terminal text selection, new widget catalogue or compositor shadow redesign. Existing functionality in these areas is preserved where present.
- Whole-window opacity also slightly attenuates text. Transparency is fixed by app kind, not exposed as a preference or new IPC capability. Shadows and rounded masks predate this work.
- No attached KDE image was available to inspect. Comparison is against the written brief only. The result has the intended landscape/panel/dock/layered composition, but Files still has a sparse list and modest icons.

## Validation

See the appended run table and associated build/validation directories. Every QEMU run uses a private test disk. build/data.img, the unrelated .gitignore edit and TigerMC checkout are preserved. Initial pre-kernel 128 MiB timeouts are retained as failed evidence; asset duplication was corrected before subsequent low-memory boot.

No claims of complete hardware, latency or resolution coverage are made beyond the runs listed. GUI benchmark samples measure their benchmark workload, not an independent end-to-end window-drag latency measurement.

## Screenshot evidence

`docs/images/premium-desktop-06.png` is an unmodified QEMU capture from `build/validation/debug-tcg-512m-visual-disk128m-1280x720/screenshots/premium-desktop.png`. It shows real Ring 3 Tiger Files and Terminal windows over the native desktop; the harness arranged them with pointer input. It is not a generated UI image. Only the underlying landscape artwork was generated.

The supplied reference was unavailable. Against the written description, this capture improves composition through the top panel, centred dock, coastal landscape, neutral chrome and visible depth. Remaining visible limitations include sparse list content, small file icons, desktop shortcut labels visible through Terminal and whole-window text attenuation. Typography already used Inter coverage antialiasing before this change and has not been replaced.

## Reproduction

- `cargo xtask visual --tcg --resolution 1600x900`: short real-input screenshot run, separate from functional tests.
- `cargo xtask smoke02 --tcg --mem 128`: complete isolated desktop, storage and persistence regression.
- `cargo xtask interactions --tcg`: full real-input desktop/file interaction regression.


Visual matrix: all four requested framebuffers were booted, captured and inspected. See [1024x768](images/premium-desktop-06-1024.png), [1280x720](images/premium-desktop-06.png), [1600x900](images/premium-desktop-06-1600.png), [1920x1080](images/premium-desktop-06-1920.png). The panel and dock fit; native window sizes stay constant as available space increases. There is no UI scaling control. The bounded wallpaper asset looks softer at high resolution. These are five-check visual runs, not full regressions at each resolution.

## Performance sample (TCG, 512 MiB)

From desktop02 run26: final benchmark repetition reports compose times of 752 us (copy), 1158 us (shared sync), 1207 us (shared zero copy) per paint at 800x600. Client times are 5.2 / 3.0 / 1.5 ms per frame respectively. These samples include different paint counts and are not a controlled before/after performance comparison.

During the 16 MiB storage load, all five typed commands executed before the write completed. Write/read took 20.762 / 29.163 seconds; slowest call 127 ms; recorded maximum input latency 90.791 ms; longest interrupt-disabled section 1.867 ms. All six apps: heap committed 53252 KiB, client surfaces 15696 KiB, window backing 8485 KiB, private process frames 11264 KiB, free frames 107118. An earlier run had input latency 171.379 ms and a 40.809 ms interrupt-disabled maximum under load. These outliers remain a responsiveness concern; hover, drag and capture latency are not separately measured.

## Final validation results (2026-11-08)

Implementation commit: `5449494`; starting commit: `ce5f1cd`. Validation and evidence are committed separately after this implementation. All paths below are under `build/validation/`; each results.txt includes the tested boot image SHA-256.

| Run | Checks / failures | Evidence directory |
| --- | ---: | --- |
| smoke128-rgb565 | 140 / 0 | `debug-tcg-128m-desktop02-disk128m-run13` |
| smoke512-current | 140 / 0 | `debug-tcg-512m-desktop02-disk128m-run26` |
| interactions-corrected | 113 / 0 | `debug-tcg-512m-interactions-disk128m-run16` |
| legacy | 94 / 0 | `debug-tcg-512m-legacy-desktop-disk128m-run19` |
| gui-fault | 47 / 0 | `debug-tcg-512m-gui-fault-disk128m-run14` |
| disk-fault | 141 / 0 | `debug-tcg-512m-disk-fault-disk128m-run10` |
| pagefault | 8 / 0 | `debug-tcg-512m-pagefault-disk128m-run10` |
| stack-overflow | 8 / 0 | `debug-tcg-512m-stack-overflow-disk128m-run10` |
| oom | 8 / 0 | `debug-tcg-512m-oom-disk128m-run10` |
| visual-1024 | 5 / 0 | `debug-tcg-512m-visual-disk128m-1024x768` |
| visual-720 | 5 / 0 | `debug-tcg-512m-visual-disk128m-1280x720` |
| visual-900 | 5 / 0 | `debug-tcg-512m-visual-disk128m-1600x900` |
| visual-1080 | 5 / 0 | `debug-tcg-512m-visual-disk128m-1920x1080` |
| visual-auto | 5 / 0 | `debug-auto-512m-visual-disk128m` |

Additional gates: `cargo fmt --all -- --check` PASS; `cargo xtask test` PASS (431 unit tests plus doc tests); `cargo clippy --workspace --exclude tiger-userspace --all-targets -- -D warnings` PASS; `cargo clippy -p tiger-kernel --target x86_64-unknown-none -- -D warnings` PASS; `cargo clippy -p tiger-userspace --target x86_64-unknown-none -- -D warnings` PASS. Kernel and userspace binaries were built by each applicable QEMU scenario. Host cache hard-link warnings are environmental and remain in the logs.

The first interaction run (`debug-tcg-512m-interactions-disk128m-run15`) failed two Size-header clicks because its old fixed coordinates assumed a visible details sidebar in a 780 px window. The corrected driver uses the current client width/details threshold; the same ascending/descending assertions pass in run16. Early low-memory boot failures (desktop02 run9/run10) are retained. Final RGB565 low-memory run13 passes all 140 checks. No assertion was removed to hide a functional failure.

The automatic-acceleration visual run passed, but the actual selected accelerator is not recorded; WHPX-specific coverage remains UNTESTED. Full regressions at all four alternate resolutions are UNTESTED; the four resolution runs are intentionally separate visual checks. Physical hardware, sustained uptime, per-control hover latency, dedicated drag latency, screenshot capture timing and precise GUI lock-duration profiling remain UNTESTED.

WORKING: native panel/dock, coastline cache, compositor opacity, shared neutral palette and coloured icons, Files list/sidebar refinements, real application behaviour covered by the suites above.

PARTIAL: professional design-system coverage, application-specific redesign, resolution independence without UI scaling, wallpaper quality at large displays, translucent text contrast.

NOT IMPLEMENTED: Files icon grid/search, Settings navigation sidebar, arbitrary wallpaper import and mode selection, blur behind windows, new font kerning/weights, terminal text selection extension, animation system, full new widget catalogue.

The original `.gitignore` change and untracked `TigerMC/` checkout are excluded from both redesign commits. Persistent user disk `build/data.img` was not used by validation. Evidence was retained; disk capacity remained above 37 GiB, so pruning was unnecessary.
