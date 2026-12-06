The photographic wallpapers are original AI-generated artwork made for StoatOS with
the built-in image generation tool. No KDE assets or screenshot pixels are included.

Each style is embedded twice as baseline JPEG and decoded by the shared
`stoat_gfx::jpeg` decoder (the same bounded decoder the Image Viewer and PDF
reader use): an 800 x 450 full image for the desktop and a 160 x 90 preview for
the Settings thumbnails. JPEG keeps five photographs smaller in the boot image
than the previous single Coast RGB565 bitmap. `coast.png` is the retained source
of the first wallpaper; the other sources are reproducible from the prompts
below.

Conversion: Lanczos reduction to 800 x 450 (quality 86, 4:2:0) and 160 x 90
(quality 80, 4:2:0). The shell samples the decoded image with a fixed-point
bilinear centre-fill, so any display aspect ratio is covered without stretching.

| Asset | Prompt |
| --- | --- |
| `coast` | Photorealistic dramatic Atlantic coastline, sweeping green rugged cliffs, turquoise ocean bay, sea stacks, golden evening sunlight, cool blue sky; panoramic landscape with no text, branding or UI. |
| `alpine` | Photorealistic alpine lake at sunrise, sharp snow-capped granite peaks mirrored in still turquoise water, a few dark pines on the near shore, soft pink and gold light on the summits, deep blue sky. |
| `rainforest` | Photorealistic deep temperate rainforest interior, tall moss-covered redwood trunks, a slender waterfall dropping between ferns, shafts of soft green light through the canopy, lush damp undergrowth. |
| `meadow` | Photorealistic wildflower meadow in late afternoon light, red poppies and white daisies in tall grass, gentle rolling hills and a single oak tree on the horizon, warm golden sunlight, soft blue sky with thin clouds. |
| `lagoon` | Photorealistic tropical lagoon seen from a low grassy bluff, clear shallow water shifting from pale sand turquoise to deep blue, limestone karst islands in the distance, coconut palms framing the left side, bright calm morning light. |

Full generation prompts:

* Coast: "Create an original premium desktop wallpaper, photorealistic dramatic
  Atlantic coastline landscape, sweeping green rugged cliffs on the left and
  lower foreground, a quiet turquoise ocean bay on the right, distant sea stacks,
  soft golden evening sunlight and cool blue sky. Wide 16:9 panoramic composition,
  sophisticated natural colours, detailed photographic textures, tranquil
  atmosphere, no text, no logos, no borders, no UI, no windows. This is solely the
  landscape background asset for a native operating system."
* Alpine: "Photorealistic alpine lake at sunrise, sharp snow-capped granite peaks
  mirrored in still turquoise water, a few dark pines on the near shore, soft pink
  and gold light on the summits, deep blue sky, wide 16:9 panoramic desktop
  wallpaper, tranquil and detailed photographic textures, no text, no logos, no
  borders, no UI."
* Rainforest: "Photorealistic deep temperate rainforest interior, tall
  moss-covered redwood trunks, a slender waterfall dropping between ferns, shafts
  of soft green light through the canopy, lush damp undergrowth, wide 16:9
  panoramic desktop wallpaper, rich natural greens, no text, no logos, no
  borders, no UI."
* Meadow: "Photorealistic wildflower meadow in late afternoon light, red poppies
  and white daisies in tall grass, gentle rolling hills and a single oak tree on
  the horizon, warm golden sunlight, soft blue sky with thin clouds, wide 16:9
  panoramic desktop wallpaper, natural colours, no text, no logos, no borders, no
  UI."
* Lagoon: "Photorealistic tropical lagoon seen from a low grassy bluff, clear
  shallow water shifting from pale sand turquoise to deep blue, limestone karst
  islands in the distance, coconut palms framing the left side, bright calm
  morning light, wide 16:9 panoramic desktop wallpaper, vivid but natural colours,
  no text, no logos, no borders, no UI."
