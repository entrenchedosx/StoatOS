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
the process's current working directory.

If the host cannot create a window (for example on a truly headless machine),
`minifb` returns an error and the executable exits with that error. This does
not affect `cargo build` or `cargo test`; those commands do not create a window.

## What the GUI does

- native window with toolbar and status bar
- address bar, Go, Back, and Forward controls
- local-file and HTTP(S) navigation
- background page loading with loading, ready, title, and error states
- vertical keyboard and mouse-wheel scrolling
- viewport resize reflow

## Automated desktop checks

The desktop crate has headless unit tests for the state machine:

```bash
cargo test -p tigerweb-desktop
```

They create no window and exercise address-bar navigation, local-file versus
URL resolution, loading/title/error transitions, Back/Forward history and
scroll restoration, and scroll clamping. A full workspace run is:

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
