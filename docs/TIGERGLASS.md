# TigerGlass (archived implementation record)

> **ARCHIVED HISTORY — not current status.** This page records the frosted-glass pass at the
> `3758f3f` era. The frosted-glass surface is now the *body* of a larger system with lensing rims,
> lighting, elevation and spring motion: read [LIQUID_GLASS.md](LIQUID_GLASS.md) for current behaviour,
> measurements and limits. The measurements, materials and "NOT IMPLEMENTED" list below are kept as history
> and must not be cited as the current material system or current status. Current feature status is in
> [STATUS.md](STATUS.md).

TigerGlass is the desktop's material system: surfaces that frost what is really behind them. This page says what is
implemented, how it works, what it costs (measured), and what is **not** done. Status words: **IMPLEMENTED AND VISUALLY
VERIFIED** (I looked at real QEMU screenshots), **IMPLEMENTED BUT VISUALLY UNVERIFIED**, **PARTIAL**, **NOT IMPLEMENTED**.
Everything is CPU rendering with integer arithmetic. There is no GPU path and nothing here claims one.

| Before | After |
| --- | --- |
| ![before](images/tigerglass-before-desktop.png) | ![after](images/tigerglass-after-desktop.png) |
| ![before](images/tigerglass-before-launcher.png) | ![after](images/tigerglass-after-launcher-smoke02.png) |
| ![before](images/tigerglass-before-snap.png) | ![after](images/tigerglass-after-snap.png) |

The "before" images are the same scenes from the previous commit (`3758f3f`). In them the desktop icons and an older
window show *through* the Terminal and Notes windows (the old "glass" was a 4-9 % alpha blend with no blur), and the panel
carried a network indicator. More after-shots: [overlapping windows](images/tigerglass-after-overlapping.png),
[Files](images/tigerglass-after-files.png), [Settings](images/tigerglass-after-settings.png),
[context menu](images/tigerglass-after-context-menu.png), and a 128 MiB machine
([clean desktop](images/tigerglass-after-clean-128mib.png), [Notes](images/tigerglass-after-notes-128mib.png)).

## How the glass works

`Canvas::frost` (`crates/tiger-gfx/src/glass.rs`) frosts a rectangle of the canvas **from the pixels already composited
behind it**: wallpaper, desktop icons and any windows below.

1. **Sample.** The backdrop is averaged into a coarse grid anchored at buffer (0, 0): 4-pixel cells (Full) or 8-pixel
   cells (Balanced), reading every second pixel.
2. **Blur.** A separable box filter (radius 2 cells at Full, 1 at Balanced, two passes of each axis, which approximates a
   Gaussian) runs on the grid.
3. **Tint.** Saturation and a luminance-adaptive tint are applied *per grid cell*: the tint gets stronger over bright
   backdrops (up to a per-material cap) so text stays readable on the sunset sky.
4. **Upsample.** Bilinear interpolation (two grid rows, then two entries per pixel, red/blue packed together) writes the
   result; the corners of the shape are blended into what was there.
5. The caller then draws its own content, a luminous rim (`glass::rim`: a top-lit outer border plus a one-pixel inner
   highlight) and shadows.

Properties that matter to a compositor that repaints damaged rectangles, each proved by a host test in `glass.rs`:

* **No seams.** The grid is anchored at buffer (0, 0), so a pixel's result does not depend on which rectangle was being
  repainted (`the_result_does_not_depend_on_which_rectangle_is_repainted` repaints the same shape in three odd pieces and
  requires bit-identical pixels).
* **Correct at the edge of a repaint.** `Desktop::paint` repaints the whole scene in the damaged rectangle grown by 32 px
  (`glass::MARGIN`, a test checks it covers the reach of every tier and material) and presents only the damaged part, so
  the blur never mixes in a stale pixel from an older frame.
* **No recursion.** A surface samples what is *below* it in the stacking order (it is painted after everything beneath),
  never itself.
* **Bounded memory.** The grid lives in one shared scratch with a hard cap of 160,000 cells (two buffers, 1.25 MiB at
  most); a bigger area automatically falls back to coarser cells. No per-pixel allocation.
* **No out-of-bounds access.** Shapes at and beyond the buffer edge are tested; reads are clamped to the readable region.

There is **no persistent blur cache**. The blur is recomputed for the damaged rectangle each time, which is what keeps it
correct when anything behind a surface moves; the cost of that choice is measured below.

## Materials and where they are used

| Material | Tint | Used by |
| --- | --- | --- |
| Clear | light, 96..176 alpha | the dock |
| Frosted | 138..214 | window chrome and windows by default, notification cards |
| Dense | 205..238 | the top panel (it carries small text over any wallpaper), Terminal and Notes windows |
| Elevated | 176..232 | the launcher, context menus, tooltips |

A window is composited as: shadow, **frosted backdrop** (Frosted, or Dense for Terminal and Notes), then the window
surface at a compositor-chosen opacity (title bar 142/255 when active, 124 when not; client area 200, Terminal 208), then
the rim and, for the active window, a thin accent line. Maximised windows keep the opaque fast path. Opacity is never taken
from application pixels.

Outside the compositor (an application drawing into its own window surface, such as its context menu) there is nothing
behind the surface to frost, so `glass::frost` falls back to a plain translucent tint there. That is stated here because
it is *transparency, not blur*.

## Quality tiers

| Tier | Grid | Chosen when |
| --- | --- | --- |
| Full Glass | 4 px cells, radius 2 | Auto at 256 MiB of usable RAM or more |
| Balanced Glass | 8 px cells, radius 1 | Auto below 256 MiB (a 128 MiB machine) |
| Lite Glass | no blur, tint only (no grid memory) | only when chosen |

Settings has a **Glass quality** row (Auto, Full, Balanced, Lite) that is persisted and applies at once. Nothing is turned
off silently: Auto only moves between Full and Balanced; Lite is never picked for you.

## Other pieces

* **Icons.** The six application icons are glass tiles (a colour gradient, an upper gloss, an inner rim, a dark edge and
  a drop-shadowed white glyph), one hue family, drawn procedurally at any size. File and folder glyphs are unchanged.
  Hover cursors were redrawn earlier (a pointing hand and a four-way arrow).
* **Panel.** Dense glass; the left side names the application in front ("Desktop" with none).
* **Window controls.** Hover and pressed states are translucent white (red for Close); the targets keep their size.
* **Motion.** A new window fades in over 160 ms (time-based, the ease-out curve is computed from the uptime clock, no
  frame counting, no busy loop). **Reduce motion** in Settings turns it off. Measured under TCG: windows painted only 2-4
  frames during the 160 ms and finished after 160-340 ms (see Measurements), so the animation is **not smooth in
  emulation**; smoothness on real hardware is unknown.
* **Settings.** Two new rows (Reduce motion, Glass quality) saved to `tiger-desktop.conf`; old config files load with
  defaults.

## Measurements (TCG, guest clock; relative figures only)

Source: `desktop: compose:` log lines (frames, mean and maximum microseconds, pixels per frame, grid size) that the
compositor now writes once a second while it is repainting, read during real window drags (`cargo xtask shots`), plus
`smoke02` and `ux` rows. Nothing here is a frame rate and none of it is hardware.

| | 512 MiB (Full) | 128 MiB (Balanced) |
| --- | --- | --- |
| Composition during window drags | mean 119 ms per frame, max 236 ms, 299k px per frame (397 us per 1000 px) | mean 68 ms, max 203 ms, 203k px (333 us per 1000 px) |
| Glass grid in use | 408 KiB | 106 KiB |
| Same drags with no blur at all (Lite, 512 MiB, an earlier build of the same tree) | about 250 us per 1000 px | not measured |
| Free frames at idle, Terminal only, before / after | 116,406 / 116,374 (-32 frames, 128 KiB) | 18,105 / 18,073 (-32 frames, 128 KiB) |
| Application launch to first window (5 launches, mean / worst) before / after | 83 / 260 ms -> 129 / 385 ms | 136 / 442 ms after (before not run) |
| Compositor read of a client window (`gui-bench`, copy / shared-sync / zero-copy) before / after | 607 / 924 / 908 -> 591 / 866 / 896 us | n/a |

Reading these honestly: blurring costs roughly a third more than not blurring on a drag under TCG, a drag frame is about a
tenth of a second here, which is **not smooth in emulation**, and app launch got slower. Whether a real CPU does a drag in
a few milliseconds is unmeasured (**UNVERIFIED**). An earlier version of the blur (per-pixel tint and interpolation) took
about 350 ms per frame; moving the tint to the grid and packing the interpolation roughly halved it.

Not measured: input latency with glass on, idle CPU use, resize smoothness, a before-glass figure for drag cost (the
pre-glass tree had no compose logging).

## Status

| Item | Status |
| --- | --- |
| Compositor frosted glass: real backdrop sampling, blur, adaptive tint, no seams, bounded memory | IMPLEMENTED AND VISUALLY VERIFIED (screenshots above; host tests for the algorithm) |
| Window glass: backdrop, per-region opacity, rim, active accent, shadows | IMPLEMENTED AND VISUALLY VERIFIED |
| Dock, panel, launcher, menus, tooltips, notifications on glass | IMPLEMENTED AND VISUALLY VERIFIED (tooltip, menu, launcher, notification each appear in a captured screenshot) |
| Glass icons for the six applications | IMPLEMENTED AND VISUALLY VERIFIED |
| Quality tiers and the Settings control | IMPLEMENTED AND VISUALLY VERIFIED at Full and Balanced; Lite was seen once (no blur, ghosting visible) |
| Window open fade, Reduce motion | PARTIAL: implemented and timed, not smooth under TCG; no close, menu, dock-hover, launcher or notification animation |
| Light theme | NOT IMPLEMENTED (all palettes are the dark ones; no half-switched light mode is offered) |
| One central token set | PARTIAL: material tints, tier grids and opacities are central (`ui/glass.rs`, `ui/theme.rs::metrics`); radii, spacing and some colours remain literals in widgets |
| Terminal selection highlight, Files breadcrumbs, a Settings category sidebar, Processes status colours | NOT IMPLEMENTED (none of these exist in the apps; the apps got the shared glass window, icons and controls, not new layouts) |
| Dock hover scaling, snap-preview animation | NOT IMPLEMENTED |
| Network indicator in the panel | REMOVED on request (use `ip` in the Terminal); the brief for this work asked for it, the earlier instruction to remove it was kept |
| GPU acceleration | NOT IMPLEMENTED |
