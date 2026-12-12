# Liquid glass (Project StoatGlass)

> **Current material and motion document.** It supersedes the retired frosted-glass
> design record, which remains in git history (see [HISTORY.md](HISTORY.md)).

This page describes the window material and the motion system: what they do, how they are computed, what they cost
(measured), and what is not done. Status words: **IMPLEMENTED AND VISUALLY VERIFIED** (confirmed in real guest
captures), **IMPLEMENTED, NOT VISUALLY VERIFIED**, **PARTIAL**, **NOT IMPLEMENTED**.

The material is original CPU code. It samples the real backdrop, bends it through the rim and lights the edge; it
uses no third-party assets. There is **no GPU path**: StoatOS has a linear framebuffer from the bootloader and
nothing else, and everything here is integer arithmetic on the CPU (the kernel target has no floating point).
Glass is a window-body material only; the top bar, dock and launcher are opaque.

![desktop](images/stoatos/desktop.png)

The renderer adds adaptive contrast, a thickness contour inside the refracting rim and a Fresnel edge term. Its
reusable materials are `glass.clear`, `glass.regular`, `glass.smoked` and `glass.frosted`. A compositor-level App
Library comparison scene exercises all of them over a slowly drifting background tile:

| Dark | Light |
| --- | --- |
| ![comparison scene, dark](images/glasslab-dark.png) | ![comparison scene, light](images/glasslab-light.png) |

The App Library reference image itself is not checked into this repository, so the comparison is against the optical
qualities listed in the brief, not a pixel-identical reproduction of Apple's renderer.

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

A surface is drawn in three steps around its own content (`kernel/src/ui/glass.rs`, `crates/stoat-gfx/src/liquid.rs`):

1. **`liquid`: backdrop, lens, tint.**
   * *Sampling.* The backdrop behind the surface is averaged into a coarse grid (4 px cells at Full, 8 px otherwise;
     large surfaces use the coarse grid because their own content covers most of it), blurred with a separable box
     filter (two passes approximate a Gaussian), then contrast-, saturation- and tint-adjusted per cell. Contrast follows
     the backdrop luminance a little, in the same direction as the adaptive tint: dark content keeps its colour, bright
     content keeps its readability. The grid is anchored at buffer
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
   * *Thickness.* Just inside the refracting rim, a soft dark contour follows the rounded shape and fades into the
     body. Its peak is a few pixels inside the silhouette, so the clear rim and its highlight stay on the outside and
     the glass reads as a thick edge rather than a plastic card.
   * *Silhouette.* Anti-aliased coverage from the same distance field, so straight edges, corners and pill ends are all
     smooth, and a surface that is fading in blends into its backdrop with the same coverage.
   * *No self-refraction.* The rim results are computed first from untouched backdrop pixels and kept in scratch
     memory, and written only after the body is drawn.
2. **The caller draws its content.**
3. **`lighting`: specular rim and edge shading**, added on top of whatever is there now. For each pixel within a few
   pixels of the outline, the normal is dotted with the direction of the light (from the upper left): a bright arc
   where the surface faces the light, a weaker glint on the opposite side, a faint sheen just inside the lit edges
   and a dark hairline on the shaded side. A narrow Fresnel term is present on every edge regardless of light
   direction, so corners keep a continuous bright contour where the directional arc would fall away. It follows
   curvature (a corner is lit gradually, not by a uniform stroke).
   White is reduced and the dark line strengthened over a bright backdrop, which is how the highlight stays visible
   on dark glass and does not glow on light glass. A *hotspot* can add light near a point: the pointer over the dock,
   the grab point of a dragged window, the row hovered in a menu. A moving window tilts the light against its motion.

*Elevation* is a shadow drawn before the surface: a wide ambient shadow and a tight contact shadow, whose strength and
offset follow the surface's elevation (an inactive window sits lower than the active one; one being carried floats
higher). Windows use precomputed separable profiles (cheap); the dock, menus, tooltips and notifications use an
analytic distance-field shadow.

*Environment adaptation.* The tint strength rises with the luminance of the backdrop (per material, capped), contrast
shifts slightly with the same signal, the rim is clearer than the body, and specular white and the dark line scale with
the luminance under them. A dark, bright, saturated or busy backdrop each therefore gives a different result; a fixed
opacity is never used.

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

| Material | Used by | Tint (base α → cap) | Blur cells | Rim width / reach | Fresnel | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `glass.clear` (Clear) | the dock's shadow profile; no product surface samples with it | 28 → 112 | 1 | 18 px, 9 | 50 | brightest, most backdrop colour, 44 dispersion; strongest thickness contour |
| `glass.regular` (Regular) | window bodies, notification cards, control shadows | 112 → 204 | 2 | 16 px, 8 | 36 | balanced clarity and text readability; 32 dispersion |
| `glass.smoked` (Smoked) | menus and popovers | 184 → 232 | 2 | 16 px, 8 | 56 | dark glossy, highest contrast, strongest inner contour; 26 dispersion |
| `glass.frosted` (Frosted) | reserved for large panels and the App Library groups | 126 → 208 | 3 | 20 px, 10 | 42 | widest scattering and bezel; 38 dispersion |
| Inactive | windows that are not in front | 174 → 220 | 2 | 12 px, 6 | 18 | weaker rim; blends to the active material as focus changes |
| Dense | Terminal, Notes and Browser window bodies | 208 → 240 | 2 | 12 px, 6 | 24 | most opaque, for text |

The three app-oriented profiles are the reusable public materials. `Inactive` and `Dense` are supporting roles for
focus and text-heavy surfaces, not extra decoration. The previous `Standard`, `Elevated`, `Menu` and `Thick` names were
call-site roles; they map to `Regular`, `Regular`/`Smoked`, `Smoked` and `Frosted` respectively.

Quality tiers (Settings → Glass quality): **Auto** chooses Full at 256 MiB or more and Balanced below; **Full** (4 px
grid, dispersion), **Balanced** (8 px grid), **Lite** (no blur; the rim still refracts and is still lit), **Opaque**
(reduced transparency: solid high-contrast surfaces, no sampling, plain outlines). Nothing is silently dropped to plain
transparency: Lite keeps the lens.

### StoatGlass Next comparison scene

The comparison scene is a developer diagnostic and is not part of a product
image. `cargo xtask glasslab` builds an image with the `glass-lab` feature, where
`Ctrl+Alt+G` replaces the wallpaper and desktop icons with a full-screen App
Library scene and `Ctrl+Alt+L` switches its backdrop between dark and light. It
is not an overlay or a screenshot: the scene is composited below the window layer,
and every panel is drawn by the same `glass::shadow` → `glass::frost` → content → `glass::light` pipeline as the rest of
the desktop. Real Files, Terminal and Calculator windows still paint above it and can be dragged across it. The two
groups deliberately use different profiles: **Productivity** is `glass.frosted`, **Utilities** is `glass.regular`; the
search capsule and footer note are `glass.smoked`.

| Dark scene | Light scene |
| --- | --- |
| ![dark comparison scene](images/glasslab-dark.png) | ![light comparison scene](images/glasslab-light.png) |

| Real window over both groups | Window dragged over the glass |
| --- | --- |
| ![Files over app groups](images/glasslab-overlap.png) | ![window dragged across glass](images/glasslab-drag.png) |

The scene has bright app tiles *behind* the glass, a saturated colour field below both groups, and overlapping real
windows. A visible lens bend is easiest to see where a tile or colour-well boundary crosses a group's rim; the interior
shows the blurred, tinted and contrast-adapted version rather than a uniform grey. Toggling the scene invalidates window
glass caches and damages the full screen, so a window cannot keep a backdrop from the previous desktop.

One of the background tiles, just under the frosted group's top edge, drifts on a four-second loop (about 36 x 20 px).
The desktop advances it every 80 ms, repaints only the tile's motion union plus the glass reach, and drops only the
window glass caches that intersect that region. This is the live proof that the lower layer is re-sampled: the lens at
the group edge bends a different part of the tile as it moves, while the rest of the scene keeps its retained pixels.

The scene's dark/light switch changes the **backdrop**, not the desktop theme. The UI is still the dark palette; the
purpose is to prove the same material adapts to luminance and colour rather than being tuned for one wallpaper.

## Motion

`crates/stoat-gfx/src/spring.rs` and `kernel/src/wm/motion.rs`. Everything is a damped spring in Q16.16 fixed point,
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

## The shell around the glass

* **Top bar and dock.** Both are opaque matte surfaces in the current palette, with one-pixel borders and four-pixel
  corners. The dock is a single inline tray: pinned slots, a separator, and a running dot under each open application
  (the focused one gets an accent dot). Magnification stays: each icon has a spring chasing a scale computed from its
  distance to the pointer, neighbours are pushed aside by exactly the width an icon gained, and the tray grows to hold
  them. Hit testing uses the icons' resting slots, so a target never moves under the pointer aiming at it.
* **Window chrome.** The title bar is an opaque strip that follows light or dark appearance; the title reads from the
  left, and minimise, maximise and close are square glyph buttons. A one-pixel border and a small radius frame the
  body, the focused window carries a short accent rule at its left edge, and the body itself is the glass surface. The
  compositor applies the rounded silhouette and edge fade from the same distance field as the body.
* **Menus and notifications.** Menus use Smoked glass and notification cards use Regular glass, both with shadow and
  light and the motion above. The launcher is an opaque panel with a real search field, not a glass sheet.
* **Applications.** The shared controls: buttons (a raised key with a lit top edge, a pressed state that sinks, an
  accent-filled primary), icon buttons, text fields (inset, accent ring and halo when focused), slim scrollbars, toggles
  with a lit knob, list rows (rounded accent selection), separators. Files, Settings, Notes, Calculator, Processes, Help,
  About and Apps draw with them; the Terminal and Browser draw their own content and changed only through their window.

## Measurements

### 22 November 2026 profile (historical)

These are the guest's own TSC timings from a **single TCG run** at 1024 MiB, 1280x800, Full Glass, with 488 MiB
committed to the guest. The host was busy (the same session had already failed image builds for memory pressure), and
TCG is not real hardware. Treat these as relative correctness/cost evidence, not a speed claim and not a comparison
with the older table below (different tree, memory size and host load).

| Open windows | Frame p50 | Worst frame | Glass stage (mean) | Damage | Glass cache |
| --- | --- | --- | --- | --- | --- |
| 1 | 60.9 ms | 71.6 ms | 22.4 ms | 384k px | 4 reused, 0 rebuilt |
| 2 | 91.4 ms | 143.7 ms | 41.7 ms | 451k px | 4 reused, 1 rebuilt |
| 4 | 157.4 ms | 225.4 ms | 62.1 ms | 522k px | 5 reused, 1 rebuilt |
| 8 | 234.8 ms | 342.1 ms | 122.5 ms | 540k px | 0 reused, 0 rebuilt |

With labels full and eight windows retained: window-manager backing **25,215 KiB**, glass bodies **13,953 KiB**
(cap 32,768 KiB), kernel heap **40,113 KiB used / 40,140 KiB peak**, **0 allocation failures**. The blur scratch was
**488 KiB** at 1280x800 Full. The work breaks down per surface in the guest's `desktop: liquid:` lines as roughly
2.8 ms grid, 2.4 ms rim lens and 1.2 ms write (about 6.5 ms of glass work per surface across the report interval).

The comparison scene itself was also exercised: with both groups, the search capsule and the note visible, the log
reported **424 KiB** of glass scratch, 29–45 surfaces per interval, 10.5–14.1 ms total per surface and frame p50 from
314 ms to 354 ms while panning a real window with the drifting tile running. That is the price of several large
Full-glass panels on a CPU renderer under TCG; it is not a hardware frame rate.

Allocations: this profile predates the shell paint-budget line, which now logs `allocations=` per settled repaint
(`kernel/src/desktop/mod.rs`). The measurable facts in the table are the bounded scratch and cache figures,
`WM_GLASS_CACHE_BYTES` staying under its cap, and no heap allocation failures during the run.
The ordinary `cargo xtask liquid` tour was idle for 7 s and produced 20 frames, 49.8 ms of composition in that second.

### Earlier optimisation history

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

**Maximised windows.** A maximised window is copied to the screen verbatim, so its title bar cannot depend on a
backdrop. The bar therefore has an opaque body of its own (`draw_chrome`), which also makes a maximised window an exact
occluder. The dark Settings capture shows the same opaque bar in the ordinary case.

## Evidence

The current captures are from the real guest, boot to desktop, driven with real input by `cargo xtask shots`
(44 checks). The older motion bursts and their host timestamps remain in
[liquid-bursts.txt](evidence/liquid-bursts.txt) and [liquid-motion.txt](evidence/liquid-motion.txt) as records of an
earlier shell.

The StoatGlass Next scene is captured by `cargo xtask glasslab --tcg` (five runtime checks: scene visible, dark →
light → dark via real `Ctrl+Alt+L`, scene driven from the keyboard, no panic). It boots the real guest, presses the
real hotkeys, opens real applications over the scene, and dumps the framebuffer. Evidence lives in
`build/validation/glasslab/`.

| What | Image |
| --- | --- |
| Desktop, top bar and dock | [desktop.png](images/stoatos/desktop.png) |
| Launcher | [launcher.png](images/stoatos/launcher.png) |
| Window bodies over the backdrop | [overlapping-windows.png](images/stoatos/overlapping-windows.png) |
| Context menu (Smoked glass) | [context-menu.png](images/stoatos/context-menu.png) |
| App Library scene, dark and light | [glasslab-dark.png](images/glasslab-dark.png), [glasslab-light.png](images/glasslab-light.png) |
| Real Files over both glass groups | [glasslab-overlap.png](images/glasslab-overlap.png) |
| A window dragged across the refracting groups | [glasslab-drag.png](images/glasslab-drag.png) |

The captures are settled frames from `cargo xtask shots` and `cargo xtask glasslab`. Motion is covered by the host
spring tests, the window-motion tests and the reduced-motion check in `cargo xtask ux`; this page does not claim that
every transition was watched frame by frame.

## Not implemented, or known limits

* **GPU acceleration**: none exists in this OS.
* **Typography**: Inter is pre-rasterised at build time with greyscale anti-aliasing. Text is drawn after, not
  through, the glass, so it stays crisp.
* **Exit animations** for menus, tooltips and the launcher: they appear with motion and disappear at once. Windows and
  notifications animate out.
* **Live resize morph**: resizing a window repaints it live and is not animated.
* **Dock auto-hide**: not implemented.
* Refraction samples only what has already been composited; a glass surface over another glass surface refracts the
  one beneath it, as intended, but not something that is drawn *later* in the frame.
* Backdrop complexity (busy detail) is handled by blur, luminance and a global per-material contrast curve; there is no
  per-pixel local-contrast or saliency adaptation.
* No HDR, bloom, environment map, true anisotropic reflection or motion blur. The highlights are analytic functions of
  the distance field and one light direction, not a rendered environment.
* **Limited scene motion**: only one background tile drifts; the colour wells and the rest of the icon field are static.
  The animation runs at a fixed 80 ms phase step, not at a measured display refresh, and there is no motion blur.

## Verification

`cargo xtask liquid --abs-pointer` boots the real image and drives it with real input while dumping the guest
framebuffer: settled screenshots plus *bursts* of back-to-back dumps during each animation (the host time of every
frame is in `bursts.txt`). It checks the window manager's log for the transitions it drove (open, focus, drag, minimise,
restore, maximise, unmaximise, close with the ghost released, reopen, switch to and from Opaque). Host tests cover the
renderer (`liquid.rs`: distance field, lens, no-fold mapping, dispersion, seam freedom, fade, shaped blit, lighting,
hotspot, shadows, scaled blit), the springs (`spring.rs`), the window motion (`motion.rs`) and the material table
(`glass.rs`).
The current tree's checks are:

| Check | Result |
| --- | --- |
| `cargo test -p stoat-gfx` | 105 passed; includes thickness contour, second-surface refraction, moving backdrop, contrast, offscreen identity, seam and partial-repaint tests |
| `cargo test -p stoat-ui` | 61 passed; includes the six-row material table and the four public profiles |
| `cargo check -p stoat-kernel`, `cargo check -p xtask` | passed |
| `cargo xtask glasscheck --tcg --mem 1024` | **240 cached-versus-reference complete-framebuffer comparisons, 0 mismatches**; eight-window cache lifecycle, shortcut moving under glass, crash/close reclaim |
| `cargo xtask glasscheck --fault glass-cache --tcg --mem 1024` | **24 comparisons, 9 mismatches**, so the comparator detects the deliberate stale-body defect (control) |
| `cargo xtask glasslab --tcg` | 5/5 scene checks: visible, dark → light → dark from real keys, keyboard-driven, no panic (last recorded) |
| `cargo xtask liquid --tcg` | 33/33 input/motion checks; Opaque round trip; 76 compose reports (last recorded) |
| `cargo xtask glassmulti --tcg` | no panic; one-/two-/four-/eight-window frame and retention profile (last recorded) |

The cached-versus-reference check is the important correctness one: every settled frame is painted twice, once through
the retained/cached path and once by a direct reference paint, and the complete framebuffers must be bit-identical. It
was run after the material changes, including a desktop icon moving under a real Terminal window.

That gate found a real one-level defect in the retained-body path: the body's backdrop stopped exactly at the lens
reach, while the direct path could read one bilinear neighbour farther, so a rim pixel changed by one level after a
focus-driven rebuild. The cached body now carries a two-pixel guard margin (`CACHE_MARGIN = MARGIN + 2`); the current
run completed **240/240** with no mismatches. No threshold or comparison was relaxed.

![context menu](images/stoatos/context-menu.png)
