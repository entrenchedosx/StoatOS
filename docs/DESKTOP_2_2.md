# Desktop and developer experience, release 2.2

Status labels: **GUEST-VERIFIED** (exercised with real input in a booted guest by `cargo xtask productivity` or
`cargo xtask apps`), **HOST-TESTED ONLY** (unit tests, never driven in a guest), **PARTIAL**, **NOT IMPLEMENTED**.

## The two intermittent failures

* **Closing a window during a drag** (interactions suite). Cause found in the *test*: after `open settings` the script
  waited a fixed 150 ms and then read the latest "Tiger Settings" window from the log. When the new window had not
  opened yet it picked the previous window of that title (already closed) and drove a stale target; the second failure
  in that run (a command that never arrived) was the same stale focus. Fixed by waiting for the window-opened log line
  (`open_window` in `scenario03.rs`). The window manager already released the grab on close; it now logs
  `wm: pointer grab released: owner window N closed` and the scenario requires that line. The original failing log is
  `build/p6/interactions-FIRST-FAIL.log`. Status: root cause identified and fixed in the harness; not reproducible
  before the fix on demand, so "fixed" rests on the code path above, not on reruns.
* **`lowmem` "0 hog processes".** That message also appears in *passing* 128 MiB runs (one hog uses all free memory and
  is the OOM victim), so it was not the failure. After `ctest` was changed to print the failed assertion, the failure
  reproduced once (512 MiB, `build/ctest-failed-1794434954`): `lowmem.c:173`, `waitpid(extra) ... == 137`. The extra
  `c-hello` process is tiny and can finish with status 0 before the test kills it, so demanding 137 was a test
  race, not a kernel defect. The check now accepts 0 or 137. Status: cause identified from kept evidence, fixed in the
  test; 128 and 512 MiB reruns pass. Whether the earlier 128 MiB and release failures were the same line is likely but
  was not captured at the time.

## New and changed features

| Area | What | Status |
| --- | --- | --- |
| Terminal | mouse selection (drag, double-click word) stable across scrolling and new output; Ctrl+Shift+C/V/A; scrollback Find (Ctrl+Shift+F, Enter/Shift+Enter, highlight); Ctrl+Left/Right/Delete word editing | GUEST-VERIFIED (selection, copy, paste, multi-line count, Find); word keys HOST-TESTED ONLY |
| Notes | word wrap (Alt+Z, display only), Find (Ctrl+F, F3), Replace / Replace all (one undo step), Go to line (Ctrl+G); existing line numbers, undo, unsaved marker | GUEST-VERIFIED incl. save and reopen with content hash |
| Files | breadcrumb path bar, type-ahead filter (Esc clears) | GUEST-VERIFIED |
| Desktop | Alt+Tab overlay (Alt+Shift+Tab, dismissed on Alt release, closed windows dropped) | GUEST-VERIFIED (3 windows; closing a window mid-gesture is by construction, not tested) |
| Dock | pin/unpin (Ctrl+P or right-click in the launcher, right-click on a pin), saved in `/home/tiger/.dock-pins`, pins of uninstalled apps removed within 1.5 s | GUEST-VERIFIED incl. reboot |
| Packages | optional `icon.tico` (16–64 px RGBA, 16 KiB max); corrupt icon refuses the package; launcher and dock show it | GUEST-VERIFIED (pixel check, refused corrupt package) |
| Apps | Tiger Calculator (own parser, no code evaluation), Tiger Help (9 searchable topics) | GUEST-VERIFIED (precedence, mouse input, divide by zero, search, topic click) |
| TigerUI | `TextField` on the shared `Field` model (selection, word keys, clipboard), `TabBar`, `Dialog`, `Progress`, `FilePicker` | HOST-TESTED ONLY: no guest application uses them yet |

## Not done

Dock/launcher entry for "Tiger Apps" beyond the existing launcher entry; Terminal context-menu "Select all";
multiline TigerUI editor; SDK example apps (file viewer, multi-window); System Monitor extensions; a guest disk-full
install test; package signatures; per-app permissions; performance measurements beyond the boot payload.

## Measurements

Boot payload 8056 KiB (was 7611 KiB before the two new apps), within the 10240 KiB budget; 128 MiB boots are part of
the regression matrix (`docs/VALIDATION.md`). No latency figures were measured; none are claimed.

## Notes on formats

`icon.tico`: `TICO`, version 1, flags 0, width, height (16–64), then width×height×4 RGBA bytes; the length must match
exactly. Dock pins file: lines `app <Tiger Name>` or `installed <id>`; unknown lines are ignored, at most six pins.
