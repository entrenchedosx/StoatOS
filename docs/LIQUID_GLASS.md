# Liquid glass (Project Liquid)

> **Current material and motion document.** The earlier frosted-glass implementation record is
> [TIGERGLASS.md](TIGERGLASS.md); it is archived history and is superseded by this page.

This page describes the desktop's material and motion system: what it does, how it is computed, what it costs
(measured), and what is **not** done. Status words: **IMPLEMENTED AND VISUALLY VERIFIED** (I looked at real guest
captures), **IMPLEMENTED, NOT VISUALLY VERIFIED**, **PARTIAL**, **NOT IMPLEMENTED**.

It is an original CPU renderer. It reproduces the observable behaviour of a lensing glass material (the backdrop is
really sampled, the rim bends it, light runs along the edges, surfaces float on springs). It is not Apple's Liquid Glass,
does not use any Apple asset or code, and does not claim to match it pixel for pixel. There is **no GPU path**: TigerOS
has a linear framebuffer from the bootloader and nothing else, and everything here is integer arithmetic on the CPU
(the kernel target has no floating point).

![desktop](images/liquid-desktop.png)

## What the compositor was, and what it is

| Question | Answer |
| --- | --- |
| How are frames composed? | `Desktop::paint` repaints the *whole scene* (wallpaper, icons, windows back to front, dock, overlays) inside each damaged rectangle grown by 32 px, into a back buffer, and presents only the damaged part. |
| Software or GPU? | Software. Integer arithmetic, no SIMD, no GPU. |
| How is a window represented? | A compositor-owned ARGB `Surface` per window (chrome drawn by the compositor, client pixels copied in), plus precomputed shadow profiles. Applications never hand the compositor alpha. |
| How are backdrop pixels reached? | They are simply the pixels already in the back buffer when a glass surface is painted: everything below it in stacking order. |
| Offscreen targets? | The per-window surfaces; a scratch for the blur grid and for the rim records (`GlassScratch`, bounded, see below). |
| Damage tracking? | `Region` of rectangles per frame. A glass surface needs valid pixels around the damage, so the repaint rectangle is grown by `MARGIN` (32 px), and every material's reach is tested to be at most that. |
| Rounded clipping, filtering? | Signed-distance coverage (1/16 px) for rounded shapes; bilinear sampling; box-blurred grid. |
| What does QEMU offer? | A linear 32-bpp framebuffer. No GPU, no vsync. Frame times below are CPU times for composition. |

## How a glass surface is drawn

A surface is drawn in three steps around its own content (`kernel/src/ui/glass.rs`, `crates/tiger-gfx/src/liquid.rs`):

1. **`liquid`: backdrop, lens, tint.**
   * *Sampling.* The backdrop behind the surface is averaged into a coarse grid (4 px cells at Full, 8 px otherwise;
     large surfaces use the coarse grid because their own content covers most of it), blurred with a separable box
     filter (two passes approximate a Gaussian), then saturated and tinted per cell. The grid is anchored at buffer
     (0, 0), so a pixel's result never depends on which rectangle was being repainted (a host test repaints one shape
     in three odd pieces and requires bit-identical pixels).
   * *Refraction.* Within the *bezel* (the rim, 8 to 18 px wide depending on the material) every pixel computes its
     depth inside the rounded shape and the outward unit normal from a signed distance field. It then samples the
     **sharp** backdrop, bilinearly, at a point displaced along that normal by `depth * ((1 - t)^2)` pixels, where `t`
     goes from 0 at the outline to 1 at the inner end of the bezel. The displacement is largest at the edge and falls
     to nothing at the inner end, and the sampled position always moves faster than the pixel does, so the surroundings
     are *compressed* into the rim (as at the edge of a water drop) and the mapping can never fold. The red, green and
     blue channels are displaced by slightly different amounts (dispersion, Full tier), which leaves a faint colour
     fringe at a high-contrast edge. The refracted rim keeps only part of the surface tint (`clarity`), so it is
     clearer than the body, and it blends into the body toward the inner end of the bezel, so there is no seam.
   * *Silhouette.* Anti-aliased coverage from the same distance field, so straight edges, corners and pill ends are all
     smooth, and a surface that is fading in blends into its backdrop with the same coverage.
   * *No self-refraction.* The rim results are computed first from untouched backdrop pixels and kept in scratch
     memory, and written only after the body is drawn.
2. **The caller draws its content.**
3. **`lighting`: specular rim and edge shading**, added on top of whatever is there now. For each pixel within a few
   pixels of the outline, the normal is dotted with the direction of the light (from the upper left): a bright arc
   where the surface faces the light, a weaker glint on the opposite side, a faint sheen just inside the lit edges
   and a dark hairline on the shaded side. It follows curvature (a corner is lit gradually, not by a uniform stroke).
   White is reduced and the dark line strengthened over a bright backdrop, which is how the highlight stays visible
   on dark glass and does not glow on light glass. A *hotspot* can add light near a point: the pointer over the dock,
   the grab point of a dragged window, the row hovered in a menu. A moving window tilts the light against its motion.

*Elevation* is a shadow drawn before the surface: a wide ambient shadow and a tight contact shadow, whose strength and
offset follow the surface's elevation (an inactive window sits lower than the active one; one being carried floats
higher). Windows use precomputed separable profiles (cheap); the dock, menus, tooltips and notifications use an
analytic distance-field shadow.

*Environment adaptation.* The tint strength rises with the luminance of the backdrop (per material, capped), the
rim is clearer than the body, and specular white and the dark line scale with the luminance under them. A dark,
bright, saturated or busy backdrop each therefore gives a different result; a fixed opacity is never used.

Bounded memory: the blur grid is at most 160,000 cells per buffer, and the rim records at most 196,608 entries (768 KiB).
A surface that would exceed either falls back to a tinted shape; it never allocates more.

*Occlusion.* A window is drawn from what the windows above it leave visible (`kernel/src/wm/occlusion.rs`). Under an
*opaque* window (a maximised one, the browser's page) it is not drawn at all. Under the *translucent client area* of
another window its content is still drawn, but its glass (shadow and blur) is not: that glass is seen through two layers
of 75 % opaque content, about 5 % of the pixel, a few levels of brightness. The decision uses only window geometry
(at most the three largest occluders per window, none for a window that is animating), never the rectangle being
repainted, so repainting any part of the screen yields exactly the pixels a full repaint would (`subtract_all` is tested
to be pointwise and independent of how the rectangle is cut). The first version of this pipeline repainted every window
under the damaged rectangle in full; with five stacked windows that was the whole cost of a drag.

### Materials (one table, not per-widget constants)

| Material | Used by | Tint (base α) | Blur | Rim width / reach | Notes |
| --- | --- | --- | --- | --- | --- |
| Clear | dock | 34 | light | 16 px, 8 | brightest, most colour, strongest dispersion |
| Standard | window glass, notifications | 120 | frosted | 14 px, 7 | adaptive to 200 |
| Elevated | tooltips, controls on glass | 120 | light | 9 px, 4 | |
| Menu | context menus, popovers | 150 | frosted | 14 px, 6 | strongest ambient shadow |
| Thick | launcher | 160 | frosted | 18 px, 8 | widest bezel |
| Inactive | windows that are not in front | 182 | frosted | 10 px, 4 | weaker rim; blends to the active material as focus changes |
| Dense | top bar, Terminal, Notes, Browser windows | 205 | frosted | 12 px, 5 | most opaque, for text |

Quality tiers (Settings → Glass quality): **Auto** chooses Full at 256 MiB or more and Balanced below; **Full** (4 px
grid, dispersion), **Balanced** (8 px grid), **Lite** (no blur; the rim still refracts and is still lit), **Opaque**
(reduced transparency: solid high-contrast surfaces, no sampling, plain outlines). Nothing is silently dropped to plain
transparency: Lite keeps the lens.

## Motion

`crates/tiger-gfx/src/spring.rs` and `kernel/src/wm/motion.rs`. Everything is a damped spring in Q16.16 fixed point,
integrated in 2 ms substeps from the *real* time since the last frame (a stalled frame is clamped to 250 ms). So a slow
frame samples the same curve further along; it never stretches or shortens it. A spring that is retargeted keeps its
position *and* velocity, which is what makes interruption safe: closing a window that is still opening, reversing a
minimise half way, grabbing a window during its open, and switching focus rapidly all bend instead of jumping (host
tests cover each).

| Motion | Spring (response, damping) | Settles in about |
| --- | --- | --- |
| Window open: scale 0.92→1 and rise 14→0 px | 320 ms, 0.80 | 250 ms |
| Window appearing: opacity | 200 ms, critical | 150 ms |
| Window closing: scale to 0.95, opacity to 0 | 230 ms, critical | 170 ms |
| Focus change: shadow height, rim strength, material blend | 180 ms, critical | 130 ms |
| Pick-up and landing of a dragged window | 240 ms, 0.66 | 250 ms, a little give |
| Minimise into the dock and restore from it | 420 ms, 0.92 | 330 ms |
| Maximise, snap and restore | 340 ms, 0.92 | 270 ms |
| Dock icon magnification, per icon | 150 ms, 0.84 | 120 ms |
| Dock launch bounce | 380 ms, 0.35 | two bounces |
| Menus, tooltips, launcher | 240 ms, 0.84 | 190 ms |
| Notifications sliding in and out | 260 ms ease-out | 260 ms |

* **Closing.** The window leaves the list at once and its application is dropped (which releases its surface and
  everything it owned). What keeps drawing is a `Ghost`: only the compositor's own pixel copy, a frame and a spring.
  There is nothing for it to read that can be freed. At most six ghosts exist; further closes just remove the window.
* **Dragging** moves the frame exactly with the pointer: there is no positional lag or elasticity, by design, so
  precision is never compromised. The motion lives in the material: the window lifts (shadow grows and sits lower), the
  rim catches light at the grab point, and the light tilts against the direction of travel.
* **Minimise** collapses toward the window's own dock button and stays in front of the other windows for the whole
  trip; restore is the same motion reversed from wherever it is.
* **Maximise, snap, restore** change the logical frame in one step (hit testing is immediate) while the picture walks
  between the two rectangles.
* **Reduced motion** (Settings) turns all of this into single steps: windows, dock, overlays, notifications.
* **Menus** grow out of the point they were opened at, their glass fading in, with the entries revealed as the shape
  widens. They do not slide: an entry never moves, so a click lands where it was aimed even during the open.

## The redesign

* **Top bar and dock.** The bar is dense glass that extends past the screen on three sides so only its lower edge has a
  lens and catches light. The dock is a floating Clear-glass pill, a gloss, a separator between pinned applications and
  running windows, a running dot under each icon (the application in front gets an accent dot), a hover highlight, and
  magnification: each icon has a spring chasing a scale computed from its distance to the pointer, neighbours are pushed
  aside by exactly the width an icon gained and the pill grows to hold them. Hit testing uses the icons' resting slots, so
  a target never moves under the pointer aiming at it.
* **Window chrome.** A translucent title sheen over the window's glass (not an opaque bar), a centred title, round
  controls (coloured while the window is active, glyphs on hover), a 12 px corner radius, and a 12 px glass border through
  which the lensed backdrop shows. The window surface is a plain rectangle; its rounded silhouette and its fade toward the
  border are applied by the compositor (`Canvas::blit_shaped`) from the same distance field.
* **Menus, tooltips, notifications, launcher.** Menu, Elevated, Standard and Thick glass with shadow and light, the
  motion above, a hover pill with an accent tint, and the light catching the rim beside a highlighted menu entry.
* **Applications.** The shared controls: buttons (a raised key with a lit top edge, a pressed state that sinks, an
  accent-filled primary), icon buttons, text fields (inset, accent ring and halo when focused), slim scrollbars, toggles
  with a lit knob, list rows (rounded accent selection), separators. Files, Settings, Notes, Calculator, Processes, Help,
  About and Apps draw with them and changed; the Terminal and Browser draw their own content and changed only through
  their window. No application's *layout* was redesigned, and Settings gained one control (the Opaque quality).

## Measurements

Same machine, same QEMU configuration (512 MiB, 1280x800), same `cargo xtask shots` tour on the baseline (HEAD
`c944a84`, unmodified), on the first liquid tree, and on the tree after the drag optimisation. The numbers are the guest's
own `desktop: compose:` log lines (frames, mean and maximum microseconds, pixels per frame, once a second while the
compositor is repainting); only seconds with five or more frames count as sustained repainting. This is composition CPU
time as the guest measures it, not a frame rate, and not a measurement of real hardware. Single runs; repeated runs of
the first liquid tree varied by up to 15 %.

| | Baseline | Liquid, first version | Liquid, optimised |
| --- | --- | --- | --- |
| Sustained-repaint seconds, frames | 37 s, 558 frames | 41 s, 924 frames | 44 s, 1135 frames |
| Mean composition per frame | 12.1 ms | 17.9 ms | 12.6 ms |
| Pixels repainted per frame | 262k | 384k | 378k |
| Cost per 1000 pixels | 46.2 us | 46.5 us | 33.5 us |
| **Window drags** (last 12 report lines): mean per frame | 13.4 ms | 26.2 ms | 15.1 ms |
| Window drags: pixels per frame, cost per 1000 pixels | 210k, 63.6 us | 383k, 68.6 us | 386k, 39.2 us |
| Window drags: worst frame | 35.3 ms | 51.3 ms | 35.9 ms |
| Glass scratch memory, peak | 408 KiB | 332 KiB | 332 KiB |
| Idle: nothing touched for 7 s, Terminal only | not measured | 21 frames, 12.4 ms of composition per second | 19 frames, 10.2 ms of composition per second |

What the optimisation was (found by profiling a drag frame on the host with the guest's own compositing calls, in the
guest's build profile: shadows 10 %, blur 56 %, window blit 30 %): **overdraw**, not slow loops. The per-pixel costs were
already tight (the blur is about 8 cycles per pixel), but every window under the damaged rectangle was frosted, shadowed
and blitted in full, so a pixel under three windows was painted three times. The fixes, in order of effect:

* *Occlusion* (above): a synthetic five-window drag frame went from 7.0 to 4.2 ms on the host.
* A blend loop specialised for the window surface (constant opacity, opaque source pixels, inverse opacity hoisted) and a
  blur interior fill that does not recompute the cell index per pixel (bit-identical output; the existing tests pass
  unchanged): 7.0 to 5.6 ms on its own, 3.5 ms together with occlusion, about half.
* Not kept: a coarser backdrop sampling for large blur cells changed nothing measurable (3.5 to 3.45 ms) and altered output.

Reading it honestly:

* **Window drags are back to about baseline**: 15.1 ms mean against 13.4 ms, and the worst drag frame is the same
  (35.9 against 35.3 ms). The compositor still repaints about 1.8 times the area it did (a lifted window's bigger shadow,
  and the lift, light-tilt and focus springs repaint the window while they settle), which is now paid for by the cheaper
  per-pixel cost. At 15 ms a drag frame is about 66 frames per second of *composition* on this host, under QEMU, with
  nothing else running; **I have not measured real hardware** and have not measured the full path including presenting.
* The worst frames of the whole tour (up to 140 ms) are the seconds in which a new application process is created: the
  desktop is task 0 and the new process preempts it. They are not composition cost, and they are not new (the baseline's
  worst frame, 47 ms, is in the same kind of second).
* More frames are repainted overall (1135 against 558) because windows now animate; that is the intended cost of motion.
* Memory did not grow: the glass scratch is smaller in the ordinary tour because large windows use the coarse grid. The
  rim records add at most 768 KiB while a very large surface (a maximised window) is being drawn. A closing window keeps
  its pixel surface for about 170 ms (the same memory it already used), at most six at once.
* Idle: with nothing touched, the compositor repaints about three times a second (the clock and the terminal caret).
  The dock does no work and allocates nothing while the pointer is away and its springs are at rest.
* Not measured: input latency, resize smoothness, frame-time variance beyond mean and worst, total desktop memory.

**A bug found while re-examining my own evidence.** The first evidence set included a maximised-window frame in which the
title bar was a solid white strip with an unreadable title. A maximised window is copied to the screen verbatim and my
new title bar is a translucent sheen, so there was nothing behind it. I had not noticed. A maximised window's bar now has
an opaque body of its own (`draw_chrome`), which also makes maximised windows exact occluders; the frame in
[liquid-maximised.png](images/liquid-maximised.png) was recaptured after the fix.

## Evidence

All of it is from the real guest, boot to desktop, driven with real input by `cargo xtask liquid --abs-pointer`
(33 checks). Frames of the animations are back-to-back framebuffer dumps; their host timestamps are in
[liquid-bursts.txt](evidence/liquid-bursts.txt) and the window manager's own frame counts in
[liquid-motion.txt](evidence/liquid-motion.txt).

| What | Image |
| --- | --- |
| Desktop, top bar and dock | [liquid-desktop.png](images/liquid-desktop.png) |
| Dock magnification, tooltip, running dots | [liquid-dock-hover.png](images/liquid-dock-hover.png) |
| Overlapping windows, one active | [liquid-overlapping.png](images/liquid-overlapping.png) |
| Focus switch | [liquid-focus.png](images/liquid-focus.png) |
| Glass menu over rocks, row hovered | [liquid-menu.png](images/liquid-menu.png) |
| A window dragged and landed | [liquid-drag-landed.png](images/liquid-drag-landed.png) |
| Files, Settings | [liquid-files.png](images/liquid-files.png), [liquid-settings.png](images/liquid-settings.png) |
| Maximised | [liquid-maximised.png](images/liquid-maximised.png) |
| Notification | [liquid-notification.png](images/liquid-notification.png) |
| Reduced transparency (high contrast) | [desktop](images/liquid-opaque-desktop.png), [Settings](images/liquid-opaque-settings.png) |
| Opening (12 frames) | [liquid-seq-open.png](images/liquid-seq-open.png) |
| Closing (10 frames, the window recedes as a ghost) | [liquid-seq-close.png](images/liquid-seq-close.png) |
| Dragging (10 frames) | [liquid-seq-drag.png](images/liquid-seq-drag.png) |
| Minimise (12 frames) and restore (12 frames) | [minimise](images/liquid-seq-minimise.png), [restore](images/liquid-seq-restore.png) |
| Maximise (10 frames) | [liquid-seq-maximise.png](images/liquid-seq-maximise.png) |

The frames of a burst are 8 to 35 ms apart on the host, so a 250 ms motion is a handful of frames, and the minimise
burst starts a few frames into the motion (the first frame already shows the window small and near the dock). There is
no video; the sheets are the closest honest substitute I could capture.

**Status of each motion.** Captured in motion in the real guest: window opening, closing, dragging, minimise, restore,
maximise (the sheets above) and the dock magnifying (the hover frames). **Implemented, but seen only as settled states
(the burst began after the motion had finished, so it is not evidence of the motion itself):** the menu emerging from its
anchor, the tooltip rising in, notifications sliding in and out, the launcher growing out of the top bar, and the dock
launch bounce. They are driven by the same springs and use the same reveal code, and the settled frames show the
result, but I have not seen those animations play.

## Not implemented, or known limits

* **GPU acceleration**: none exists in this OS.
* **Light appearance**: NOT IMPLEMENTED. The palette is dark only; there is a reduced-transparency tier, not a light
  theme.
* **Typography**: the glyph rasteriser is unchanged (Inter, pre-rasterised at build time, greyscale anti-aliasing).
  Layout and weights changed (centred titles, medium-weight controls); text is crisp because it is drawn after, not
  through, the glass, but the renderer itself was not improved.
* **Exit animations** for menus, tooltips and the launcher: they appear with motion and disappear at once. Windows and
  notifications animate out.
* **Live resize morph**: resizing a window repaints it live and is not animated.
* **Dock auto-hide**: not implemented.
* **Application layouts** were not redesigned, only the shared controls, so some interiors are still plain.
* Refraction samples only what has already been composited; a glass surface over another glass surface refracts the
  one beneath it, as intended, but not something that is drawn *later* in the frame.
* Backdrop complexity (busy detail) is handled by blur and luminance only; there is no local-contrast adaptation.

## Verification

`cargo xtask liquid --abs-pointer` boots the real image and drives it with real input while dumping the guest
framebuffer: settled screenshots plus *bursts* of back-to-back dumps during each animation (the host time of every
frame is in `bursts.txt`). It checks the window manager's log for the transitions it drove (open, focus, drag, minimise,
restore, maximise, unmaximise, close with the ghost released, reopen, switch to and from Opaque). Host tests cover the
renderer (`liquid.rs`: distance field, lens, no-fold mapping, dispersion, seam freedom, fade, shaped blit, lighting,
hotspot, shadows, scaled blit), the springs (`spring.rs`), the window motion (`motion.rs`) and the material table
(`glass.rs`).

![menu](images/liquid-menu.png)
