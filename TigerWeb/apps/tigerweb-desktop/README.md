# TigerWeb desktop host

This crate is the native development window for TigerWeb. It uses `minifb` for
the window and input backend and the public `tigerweb` engine API for loading,
layout, and painting. The engine crates do not depend on `minifb`; this host can
be replaced by a TigerOS-specific window and framebuffer adapter.

## Build

From the TigerWeb workspace:

```bash
cargo build -p tigerweb-desktop
```

The build does not create or require a window. On Linux, `minifb` needs its
X11/Wayland development packages available at build time; on this Windows
machine no additional display SDK was required.

## Launch

With a display available:

```bash
cargo run -p tigerweb-desktop -- examples/sample.html
```

With no argument, the host opens the bundled `examples/sample.html` if it is
present, otherwise it renders the embedded copy. A URL or an existing local
path can be entered in the address bar. Relative local paths resolve against
the process's current working directory first, then the executable directory,
then the TigerWeb workspace root. This also lets `examples/sample.html` work
when the binary is launched from `target/release` or `apps/tigerweb-desktop`.

If the host cannot create a window (for example on a truly headless machine),
`minifb` returns an error and the executable exits with that error. This does
not affect `cargo build` or `cargo test`; those commands do not create a window.

## What the GUI does

- native window with toolbar and status bar
- caret-aware address bar with select-all, Backspace/Delete, Home/End and
  left/right movement; `Ctrl+L` focuses and selects the address
- Go, Back, and Forward controls with hover/pressed feedback
- local-file and HTTP(S) navigation, including relative links and same-page
  fragments
- clickable page links resolved against the current document URL; hovering
  highlights the target line, shows the redacted target in the status bar and
  changes the pointer to a hand cursor
- background page loading with loading, ready, title, and error states; stale
  results from an older navigation are discarded by generation
- vertical keyboard and mouse-wheel scrolling
- clickable/draggable scrollbar with proportional thumb
- viewport resize reflow, including restoring history pages at the new size

## Automated desktop checks

The desktop crate has headless unit tests for the state machine:

```bash
cargo test -p tigerweb-desktop
```

They create no window and exercise address-bar navigation and editing, local-file
versus URL resolution (including workspace-relative example paths), link
hit-testing and navigation, hover cursor/redraw behavior, loading/title/error
transitions, Back/Forward history and scroll restoration, stale-load rejection,
in-flight cancellation, scroll clamping and scrollbar mapping. A full workspace run is:

```bash
cargo test --workspace
```

## Not implemented yet

The desktop shell is a development host, not a finished browser product. It
does not have tabs, bookmarks, downloads, developer tools, a settings UI, a
sandboxed renderer, or the final TigerOS-native shell. The engine itself also
does not claim modern-site or Edge-level compatibility. See the workspace
[README](../../README.md) and [roadmap](../../docs/roadmap.md) for the current
engine boundaries.
