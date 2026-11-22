# Third-party Windows x64 application: Notepad (MASM)

This is an independently developed, MIT-licensed Windows GUI application used
as an unchanged third-party compatibility probe. It is not part of TigerOS and
is not built by this repository.

- Upstream: https://github.com/wesmar/notepad
- Release asset: https://github.com/wesmar/notepad/releases/download/notepad/notepad.zip
- Author: Marek Wesolowski
- License: MIT (the exact upstream text is in `LICENSE.md` here)
- Architecture: AMD64 PE32+ GUI subsystem
- SHA-256: `7f2ebe9a4daa3817690a0f83a3980a4fd5d831674d7246630b68f9c93c9cda5d`
- File: `Notepad_x64.exe` (24,576 bytes)

The image imports KERNEL32, USER32, GDI32, COMDLG32, SHELL32, SHLWAPI and
ADVAPI32, including common-dialog, shell-tray, menu, printing, font and
registry entry points that TigerWin does not implement in Phase 40. TigerWin
parses the authentic image and then stops at the unresolved
`KERNEL32.dll!MulDiv` import; the acceptance gate checks that precise
diagnostic. It does not claim that this application runs.

The upstream project is not affiliated with TigerOS. Its binary is included
only for compatibility testing; the MIT license permits redistribution.
