# Phase 76: product hardening and launcher usability

This pass removed developer-only surface from the product and fixed a real
launcher bug. It is a usability and robustness pass, not a frame-time claim.

## What was wrong

- The launcher took only the first **12** entries. The product ships **14**
  built-in applications, so Image Viewer and PDF Reader never appeared in the
  default list; only typing their names could start them.
- Row text had no width limit. Optional package manifests supplied long
  descriptions ("System information and StoatOS version details") that ran
  under the Pinned tag and off the panel edge.
- The launcher header put a 40 px mark, a 20 px title and the search field in
  overlapping bands: the search field began 28 px into a header whose mark ran
  to 40 px, and it crossed the title's descender area.
- `Ctrl+Alt+G` exposed a full-screen StoatGlass comparison scene in **every**
  build. It is a compositor diagnostic, not a desktop feature, and while it was
  visible its drifting tile damaged a large backdrop region every 80 ms.
- The tooltip path called `unwrap()` on a value it had only just checked was
  present.

## What changed

- The launcher now derives its row capacity from the taskbar position. At
  1280x800 that is **14 rows** (panel 680 px, row pitch 39 px, first row centre
  y=129), so every built-in application is visible without typing. Installed
  applications beyond the panel height scroll with the wheel, PageUp/PageDown
  or the arrow keys, and a slim thumb appears only when there is more than one
  screenful.
- Row names and descriptions are drawn clipped to the width the row owns, with
  space reserved for the Pinned tag. Long package text can no longer collide
  with chrome.
- The header gives the mark and title one band and the search field the next,
  so nothing overlaps.
- Shipped optional package descriptions were shortened to fit the row:
  Browser, Help, Calculator, About and Code now use the same one-line text as
  the built-in launcher entries.
- The StoatGlass scene is behind the `glass-lab` Cargo feature. A product build
  compiles the 238-line scene out and has no shortcut for it;
  `cargo xtask glasslab` still builds the diagnostic image with the feature.
- The desktop no longer has an unchecked `unwrap` in the tooltip path.
- Settings now describes itself as "Appearance, desktop and mouse", which is
  what the page contains.

## Measured result

| Metric | Before | After |
| --- | ---: | ---: |
| Built-in applications in the default launcher | 12 of 14 | **14 of 14** |
| Panel height at 1280x800 | 672 px | 680 px |
| Row pitch | 39 px | 39 px |
| Boot ELF | 3,231,072 bytes | **3,226,376 bytes** (-4,696) |
| Initramfs | 1,515,520 bytes (1,480 KiB) | **1,515,520 bytes (1,480 KiB)** |

The kernel got smaller even though the launcher gained scrolling, because the
comparison scene left the product build. The initramfs is byte-for-byte
unchanged and still 1,480 KiB against the unchanged 2,856 KiB budget.

## Verification

| Gate | Result |
| --- | --- |
| build | **PASS** |
| host (`cargo xtask test`) | **804 passed, 0 failed across 29 suites** |
| UX (`ux --tcg --mem 512`) | **389 checks, 0 failed** |
| screenshot scenario (`shots --tcg`) | **22 checks, 0 failed** |
| visual (`visual --tcg --resolution 1280x800`) | **5 checks, 0 failed** |
| boot limit (`bootlimit --tcg`) | **8 checks, 0 failed** |
| package flow (`pkgflow --tcg --mem 128`) | **102 checks, 0 failed** |
| browser (`browser --tcg`) | **BLOCKED**: `build/ext/gecko-build/dist/bin/js` is absent |

Package flow confirms the boot ELF and initramfs stay byte-identical through
install, update, removal and reboot (3,226,376 / 1,515,520 bytes). UX and the
screenshot scenario both start applications through the real launcher; the
screenshot run also clicks the Files, Settings, Processes and System
Information rows after the header change.

The launcher was inspected in the captured frame:
[launcher.png](launcher.png). It shows all 14 rows, the two-line header without
overlap, and fully visible Restart/Shut down buttons. The rest of the desktop
was inspected at 1280x800 through the visual and shot captures; the Settings
page, terminal, dock and wallpaper are unchanged.

Not rerun in this pass: `apps`, `adversarial` and `app-store`. They do not touch
the launcher, package text or the `glass-lab` feature, and their Phase 75 runs
were green. Browser remains blocked by the pre-existing missing JavaScript
shell, not by this change. Repository-wide `cargo fmt --all -- --check` still
reports pre-existing formatting in unrelated files; the launcher file itself is
formatted.

## Raw logs

`build/ux-hardening-final.log`, `build/host-hardening.log`,
`build/shots-hardening2.log`, `build/visual-hardening.log`,
`build/bootlimit-hardening.log` and `build/pkgflow-hardening.log` alongside the
standard validation directories.
