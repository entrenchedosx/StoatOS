# Roadmap

This is the current work list. [STATUS.md](STATUS.md) owns what already works;
nothing here should be presented as shipped.

## Desktop and everyday apps

- A screenshot utility with selection, save and clipboard export.
- Music and video playback: audio decoding, a small player and media
  associations. The current audio path plays a generated tone only.
- A calendar and a richer notes workflow; the current Notes editor has no word
  wrap.
- Shared text input across applications, an Alt+Tab switcher overlay, terminal
  output selection and job control.
- Accessibility controls and keyboard layout selection. Light and dark
  appearance already ship.
- Taskbar previews and a quick-settings surface.

## Files and storage

- Modification-time sorting; picture thumbnails already decode in Files.
- Removable-media mount/unmount and hot-plug.
- Safe cross-filesystem Trash and crash-consistent file operations.
- A host-interoperable persistent filesystem or a documented migration path.

## Packages, install and recovery

- A consumer-facing update channel and rollback policy.
- Installer and recovery testing on disposable disks only; physical-disk
  installation is not supported yet.
- Stronger publisher-key rotation and package revocation.

## Compatibility

- Stoat Browser: CORS and mixed-content enforcement, dynamic `import()`, import
  maps, full event defaults, proxy and media support.
- StoatWin: more of the Win32 API, CRT startup, synchronization and process
  creation. There is no general Windows application support today.
- Firefox/Gecko: the port remains blocked by the runtime and dependency surface
  documented in [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md).

## Platform

- Physical-hardware validation, accelerated QEMU runs and a second graphics
  backend.
- Per-CPU scheduling for ordinary applications, once the SMP investigation is
  closed.
- Multi-user identities, file ownership and per-user permissions.
- Crash-consistency and power-loss testing beyond the current injected faults.
- A stable external SDK versioning policy and more native application examples.

## Documents and media

- Broader PDF support: encryption, inline images, more stream filters and
  embedded fonts.
- Progressive and CMYK JPEG, EXIF orientation, panning, GIF/WebP and APNG.
- Document editing beyond Notes and CSV.
