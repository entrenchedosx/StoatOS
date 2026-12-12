//! File-type associations: which application opens a file.
//!
//! The decision uses the name first and, for names that say nothing, a look at
//! the first bytes of the content, so a binary file is never handed to a text
//! editor just because its name has no extension.

/// What opening a file should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handler {
    /// Open in the text editor.
    TextEditor,
    /// Run it as a program (a Ring 3 ELF).
    Program,
    /// Launch it through the StoatWin Windows compatibility runtime.
    WindowsProgram,
    /// An application package (`.sapp`): review and install it.
    Package,
    /// A ZIP archive: browse its contents and extract them.
    Archive,
    /// A raster image: display it in the Image Viewer.
    ImageViewer,
    /// A PDF document: read it in the PDF Reader.
    PdfViewer,
    /// A comma-separated sheet: edit it in StoatSheet.
    Sheet,
    /// Nothing is associated with this kind of file.
    Unsupported,
}

/// Extensions (lowercase, no dot) of plain-text formats.
const TEXT: &[&str] = &[
    "txt", "md", "markdown", "log", "conf", "cfg", "ini", "toml", "json", "yaml", "yml", "tsv", "rs", "c", "h", "py", "sh", "js", "html",
    "css", "xml", "rst", "tex", "diff", "patch",
];

/// Extensions of formats that are not text and have no viewer yet.
const BINARY: &[&str] = &[
    "gif", "ico", "webp", "gz", "tar", "xz", "7z", "bin", "img", "iso", "o", "a", "so", "dll", "ttf", "otf", "wav", "mp3", "mp4", "ogg",
    "ppm",
];

/// Whether the name has an extension the Image Viewer decodes. The viewer and
/// Files share this predicate, so a name cannot be routed one way by one and
/// shown as unsupported by the other.
pub fn is_image_name(name: &str) -> bool {
    by_name(name) == Some(Handler::ImageViewer)
}

/// Whether a file has a current or importable application-package extension.
pub fn is_package_name(name: &str) -> bool {
    by_name(name) == Some(Handler::Package)
}

/// The handler a file's name decides, or `None` when the name says nothing
/// (unknown or missing extension) and the content must be inspected with
/// [`looks_like_text`]. [`Handler::Unsupported`] is only returned for known
/// binary formats.
pub fn by_name(name: &str) -> Option<Handler> {
    let extension = name.rfind('.').filter(|&dot| dot > 0 && dot + 1 < name.len()).map(|dot| &name[dot + 1..]);
    let extension = extension?;
    let matches = |list: &[&str]| list.iter().any(|known| known.eq_ignore_ascii_case(extension));
    if extension.eq_ignore_ascii_case("sapp") || extension.eq_ignore_ascii_case("tapp") {
        Some(Handler::Package)
    } else if extension.eq_ignore_ascii_case("elf") {
        Some(Handler::Program)
    } else if extension.eq_ignore_ascii_case("exe") {
        Some(Handler::WindowsProgram)
    } else if extension.eq_ignore_ascii_case("zip") {
        Some(Handler::Archive)
    } else if extension.eq_ignore_ascii_case("png")
        || extension.eq_ignore_ascii_case("bmp")
        || extension.eq_ignore_ascii_case("jpg")
        || extension.eq_ignore_ascii_case("jpeg")
    {
        Some(Handler::ImageViewer)
    } else if extension.eq_ignore_ascii_case("pdf") {
        Some(Handler::PdfViewer)
    } else if extension.eq_ignore_ascii_case("csv") {
        Some(Handler::Sheet)
    } else if matches(TEXT) {
        Some(Handler::TextEditor)
    } else if matches(BINARY) {
        Some(Handler::Unsupported)
    } else {
        None
    }
}

/// Whether `head` (the start of a file) is plain text: valid UTF-8 apart from a
/// possibly truncated final character, no NUL bytes, and no run of control
/// characters beyond the usual whitespace.
pub fn looks_like_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    let text = match core::str::from_utf8(head) {
        Ok(text) => text,
        // A read that stops inside a multi-byte character is still text.
        Err(error) if error.error_len().is_none() => match core::str::from_utf8(&head[..error.valid_up_to()]) {
            Ok(text) => text,
            Err(_) => return false,
        },
        Err(_) => return false,
    };
    text.chars().filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{0c}' | '\u{1b}')).count() * 20 <= text.chars().count()
}

/// Decides how to open `name`, given a way to read its first bytes.
pub fn handler_for(name: &str, read_head: impl FnOnce() -> Option<alloc::vec::Vec<u8>>) -> Handler {
    by_name(name).unwrap_or_else(|| match read_head() {
        Some(head) if head.is_empty() || looks_like_text(&head) => Handler::TextEditor,
        _ => Handler::Unsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn names_decide_known_types_case_insensitively() {
        assert_eq!(by_name("notes.txt"), Some(Handler::TextEditor));
        assert_eq!(by_name("README.MD"), Some(Handler::TextEditor));
        assert_eq!(by_name("main.rs"), Some(Handler::TextEditor));
        assert_eq!(by_name("stoat-notes.elf"), Some(Handler::Program));
        assert_eq!(by_name("PROGRAM.ELF"), Some(Handler::Program));
        assert_eq!(by_name("hello.exe"), Some(Handler::WindowsProgram));
        assert_eq!(by_name("HELLO.EXE"), Some(Handler::WindowsProgram));
        assert_eq!(by_name("hello.SAPP"), Some(Handler::Package));
        assert_eq!(by_name("photo.PNG"), Some(Handler::ImageViewer));
        assert_eq!(by_name("diagram.BMP"), Some(Handler::ImageViewer));
        assert_eq!(by_name("photo.JPG"), Some(Handler::ImageViewer));
        assert_eq!(by_name("photo.jpeg"), Some(Handler::ImageViewer));
        assert_eq!(by_name("manual.PDF"), Some(Handler::PdfViewer));
        assert_eq!(by_name("budget.CSV"), Some(Handler::Sheet));
        assert!(is_image_name("photo.png"));
        assert!(is_image_name("photo.jpg"));
        assert_eq!(by_name("backup.ZIP"), Some(Handler::Archive));
        assert_eq!(by_name("archive.tar"), Some(Handler::Unsupported));
    }

    #[test]
    fn names_without_a_usable_extension_defer_to_content() {
        for name in ["Makefile", "LICENSE", ".bashrc", "trailingdot.", "data.xyz", "a.b.unknown"] {
            assert_eq!(by_name(name), None, "{name}");
        }
        // Only the final extension counts.
        assert_eq!(by_name("backup.tar.txt"), Some(Handler::TextEditor));
        assert_eq!(by_name("notes.txt.png"), Some(Handler::ImageViewer));
    }

    #[test]
    fn content_sniffing_accepts_text_and_rejects_binary() {
        assert!(looks_like_text(b"plain ascii\nwith lines\r\n\tand tabs"));
        assert!(looks_like_text("héllo wörld — ünïcode".as_bytes()));
        assert!(looks_like_text(b""));
        assert!(!looks_like_text(b"\x7fELF\x02\x01\x01\0\0\0"));
        assert!(!looks_like_text(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d]));
        assert!(!looks_like_text(&[0xff, 0xfe, 0xfd, 0xfc]), "invalid UTF-8 in the middle");
        let mut mostly_control = vec![b'a'; 10];
        mostly_control.extend([0x01u8; 10]);
        assert!(!looks_like_text(&mostly_control));
    }

    #[test]
    fn a_read_ending_inside_a_character_is_still_text() {
        let full = "ééééé".as_bytes();
        assert!(looks_like_text(&full[..full.len() - 1]), "cut in the middle of the last character");
    }

    #[test]
    fn handler_reads_content_only_when_the_name_is_inconclusive() {
        let never = || -> Option<alloc::vec::Vec<u8>> { panic!("must not read the file") };
        assert_eq!(handler_for("a.txt", never), Handler::TextEditor);
        assert_eq!(handler_for("a.exe", never), Handler::WindowsProgram);
        assert_eq!(handler_for("a.png", never), Handler::ImageViewer);
        assert_eq!(handler_for("a.jpg", never), Handler::ImageViewer);
        assert_eq!(handler_for("a.pdf", never), Handler::PdfViewer);
        assert_eq!(handler_for("a.csv", never), Handler::Sheet);
        assert_eq!(handler_for("a.zip", never), Handler::Archive);
        assert_eq!(handler_for("script", || Some(b"echo hi\n".to_vec())), Handler::TextEditor);
        assert_eq!(handler_for("empty", || Some(vec![])), Handler::TextEditor);
        assert_eq!(handler_for("blob", || Some(vec![0, 1, 2, 3])), Handler::Unsupported);
        assert_eq!(handler_for("unreadable", || None), Handler::Unsupported);
    }
}
