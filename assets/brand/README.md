# StoatOS artwork

`stoat-mark.svg` is the master artwork. Its silhouette combines the stoat’s raised head, long body and contrasting tail tip in a 96-unit grid. The graphics crate generates its renderer coordinates from this file at build time. The launcher, dock and installer use the same artwork.

The primary colors are forest `#17352b`, ivory `#f3eee0` and sage `#9ab7a3`. The symbol is designed for 16 pixels and up. Inter is used for system UI and the wordmark. See the Inter license in `assets/fonts`.

Run `python scripts/render_brand.py` with Pillow installed to regenerate the raster sizes, favicon, monochrome, wordmark variants and splash artwork. `stoat-256.png` is sized for repository avatars. The guest draws its splash in the framebuffer from the same vector coordinates.
