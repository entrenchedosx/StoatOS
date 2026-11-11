//! High-level engine facade used by applications and tests.

use std::fmt;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use tigerweb_core::{Color, LimitExceeded, LimitKind, ResourceLimits, Viewport};
use tigerweb_css::{parse_stylesheet, resolve_styles, CssError, StyledDocument, Stylesheet};
use tigerweb_dom::Dom;
use tigerweb_html::{find_base_href, find_title, parse_html, HtmlError};
use tigerweb_layout::{layout_document, LayoutError, LayoutTree, ScrollState};
use tigerweb_net::{HttpClient, NetError};
use tigerweb_platform::{file_url_to_path, FileSystem, PlatformError};
use tigerweb_render::{build_display_list_with_background, rasterize, BitmapFont, DisplayList, Surface};
use tigerweb_security::{Policy, SecurityError};
use tigerweb_url::{Url, UrlError};

/// Engine configuration.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub policy: Policy,
    pub viewport: Viewport,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig { policy: Policy::strict(), viewport: Viewport::new(1024.0, 768.0) }
    }
}

impl EngineConfig {
    /// Development configuration: permits local files, loopback and private
    /// network destinations. Not suitable for a hostile network.
    pub fn development(viewport: Viewport) -> Self {
        EngineConfig { policy: Policy::host_development(), viewport }
    }
}

/// A parsed, styled and laid-out document.
#[derive(Clone)]
pub struct Page {
    /// URL the page was fetched from, if any.
    pub url: Option<Url>,
    /// Document URL after applying `<base href>`.
    pub base_url: Option<Url>,
    pub dom: Dom,
    pub styles: StyledDocument,
    pub layout: LayoutTree,
    pub title: Option<String>,
    /// Non-fatal parser/CSS diagnostics and engine limitations encountered.
    pub diagnostics: Vec<String>,
    pub viewport: Viewport,
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("url", &self.url)
            .field("title", &self.title)
            .field("viewport", &self.viewport)
            .field("nodes", &self.dom.node_count())
            .field("diagnostics", &self.diagnostics.len())
            .finish()
    }
}

/// Fatal failures from any engine layer.
#[derive(Debug)]
pub enum EngineError {
    Url(UrlError),
    Security(SecurityError),
    Network(NetError),
    Html(HtmlError),
    Css(CssError),
    Layout(LayoutError),
    Platform(PlatformError),
    Limit(LimitExceeded),
    HttpStatus { status: u16, reason: String, url: String },
    UnsupportedContentType(String),
    UnsupportedScheme(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Url(err) => write!(f, "invalid URL: {err}"),
            EngineError::Security(err) => write!(f, "blocked: {err}"),
            EngineError::Network(err) => write!(f, "network error: {err}"),
            EngineError::Html(err) => write!(f, "HTML error: {err}"),
            EngineError::Css(err) => write!(f, "CSS error: {err}"),
            EngineError::Layout(err) => write!(f, "layout error: {err}"),
            EngineError::Platform(err) => write!(f, "platform error: {err}"),
            EngineError::Limit(err) => write!(f, "limit exceeded: {err}"),
            EngineError::HttpStatus { status, reason, url } => {
                write!(f, "HTTP {status} {reason} for {url}")
            }
            EngineError::UnsupportedContentType(content_type) => {
                write!(f, "unsupported content type '{content_type}'")
            }
            EngineError::UnsupportedScheme(scheme) => {
                write!(f, "unsupported scheme '{scheme}'")
            }
        }
    }
}

impl std::error::Error for EngineError {}

impl From<UrlError> for EngineError {
    fn from(value: UrlError) -> Self {
        EngineError::Url(value)
    }
}

impl From<SecurityError> for EngineError {
    fn from(value: SecurityError) -> Self {
        EngineError::Security(value)
    }
}

impl From<NetError> for EngineError {
    fn from(value: NetError) -> Self {
        EngineError::Network(value)
    }
}

impl From<HtmlError> for EngineError {
    fn from(value: HtmlError) -> Self {
        EngineError::Html(value)
    }
}

impl From<CssError> for EngineError {
    fn from(value: CssError) -> Self {
        EngineError::Css(value)
    }
}

impl From<LayoutError> for EngineError {
    fn from(value: LayoutError) -> Self {
        EngineError::Layout(value)
    }
}

impl From<PlatformError> for EngineError {
    fn from(value: PlatformError) -> Self {
        EngineError::Platform(value)
    }
}

impl From<LimitExceeded> for EngineError {
    fn from(value: LimitExceeded) -> Self {
        EngineError::Limit(value)
    }
}

/// The browser engine: rendering, styling, layout and network/file loading.
pub struct Engine {
    config: EngineConfig,
    http: HttpClient,
    font: BitmapFont,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        let http = HttpClient::new(config.policy.clone());
        Engine { config, http, font: BitmapFont::new() }
    }

    /// Construct with an injected HTTP client (used by tests and hosts).
    pub fn with_client(config: EngineConfig, http: HttpClient) -> Self {
        Engine { config, http, font: BitmapFont::new() }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn policy(&self) -> &Policy {
        &self.config.policy
    }

    pub fn limits(&self) -> &ResourceLimits {
        &self.config.policy.limits
    }

    /// Parse, style and lay out an HTML string.
    pub fn render_html(&self, html: &str, url: Option<&Url>, viewport: Viewport) -> Result<Page, EngineError> {
        let limits = self.limits();
        let parsed = parse_html(html, limits)?;
        let mut diagnostics: Vec<String> =
            parsed.diagnostics.iter().map(|diagnostic| format!("HTML @{}: {}", diagnostic.offset, diagnostic.message)).collect();

        let sheets = collect_stylesheets(&parsed.dom, limits, &mut diagnostics)?;
        let sheet_refs: Vec<&Stylesheet> = sheets.iter().collect();
        let styles = resolve_styles(&parsed.dom, &sheet_refs, limits)?;
        let layout = layout_document(&parsed.dom, &styles, viewport, &self.font, limits)?;

        let title = find_title(&parsed.dom);
        let base_url = url.and_then(|url| find_base_href(&parsed.dom).and_then(|href| url.resolve(&href).ok())).or_else(|| url.cloned());

        Ok(Page { url: url.cloned(), base_url, dom: parsed.dom, styles, layout, title, diagnostics, viewport })
    }

    /// Re-run layout after a viewport change. Parsing and styling are reused.
    pub fn reflow(&self, page: &mut Page, viewport: Viewport) -> Result<(), EngineError> {
        page.layout = layout_document(&page.dom, &page.styles, viewport, &self.font, self.limits())?;
        page.viewport = viewport;
        Ok(())
    }

    /// Fetch and render a URL (`http`, `https` or `file`).
    pub fn load(&self, url: &Url, filesystem: &dyn FileSystem) -> Result<Page, EngineError> {
        self.config.policy.check_url(url)?;
        let viewport = self.config.viewport;

        match url.scheme() {
            "file" => {
                let path = file_url_to_path(url)?;
                let bytes = filesystem.read(&path, self.limits().max_document_bytes)?;
                let html = String::from_utf8_lossy(&bytes).into_owned();
                self.render_html(&html, Some(url), viewport)
            }
            "http" | "https" => {
                let response = self.http.get(url)?;
                if !response.is_success() {
                    return Err(EngineError::HttpStatus {
                        status: response.status,
                        reason: response.reason,
                        url: response.url.as_ref().map(|url| url.to_string()).unwrap_or_else(|| url.to_string()),
                    });
                }
                if let Some(content_type) = &response.content_type {
                    if !content_type.is_html() && !content_type.mime.starts_with("text/") {
                        return Err(EngineError::UnsupportedContentType(content_type.mime.clone()));
                    }
                }
                let final_url = response.url.clone().unwrap_or_else(|| url.clone());
                let html = response.text_lossy();
                self.render_html(&html, Some(&final_url), viewport)
            }
            other => Err(EngineError::UnsupportedScheme(other.to_string())),
        }
    }

    /// Load on a background thread. Host-adapter convenience; TigerOS should
    /// use its task system.
    pub fn load_async(self: Arc<Self>, url: Url, filesystem: Arc<dyn FileSystem>) -> Receiver<Result<Page, EngineError>> {
        let (sender, receiver) = mpsc::channel();
        let _ = std::thread::Builder::new().name("tigerweb-load".to_string()).spawn(move || {
            let _ = sender.send(self.load(&url, filesystem.as_ref()));
        });
        receiver
    }

    /// Canvas colour propagated from the body background, matching the common
    /// browser behaviour for simple pages.
    pub fn canvas_color(&self, page: &Page) -> Color {
        for tag in ["body", "html"] {
            if let Some(id) = page.dom.first_element_by_tag(tag) {
                if let Some(style) = page.styles.style(id) {
                    if style.background_color.a > 0 {
                        return style.background_color;
                    }
                }
            }
        }
        Color::WHITE
    }

    /// Build a display list for the current scroll position.
    pub fn paint(&self, page: &Page, scroll: ScrollState) -> DisplayList {
        build_display_list_with_background(&page.layout, scroll.offset_y, self.canvas_color(page))
    }

    /// Paint directly into an RGBA surface.
    pub fn render_to_surface(&self, page: &Page, scroll: ScrollState, surface: &mut Surface) {
        let list = self.paint(page, scroll);
        rasterize(&list, surface);
    }

    /// Font metrics used by layout.
    pub fn font(&self) -> &BitmapFont {
        &self.font
    }
}

fn collect_stylesheets(dom: &Dom, limits: &ResourceLimits, diagnostics: &mut Vec<String>) -> Result<Vec<Stylesheet>, CssError> {
    let mut sheets = Vec::new();
    let mut total = 0usize;

    for node in dom.elements_by_tag("style") {
        if let Some(content_type) = dom.attr(node, "type") {
            if !content_type.eq_ignore_ascii_case("text/css") {
                continue;
            }
        }
        let css = dom.text_content(node);
        total += css.len();
        if total > limits.max_css_bytes {
            return Err(CssError::Limit(LimitExceeded::new(LimitKind::CssBytes, limits.max_css_bytes, total)));
        }
        let sheet = parse_stylesheet(&css, limits)?;
        for diagnostic in &sheet.diagnostics {
            diagnostics.push(format!("CSS @{}: {}", diagnostic.offset, diagnostic.message));
        }
        sheets.push(sheet);
    }

    let has_external_stylesheet = dom.elements_by_tag("link").any(|node| {
        dom.attr(node, "rel").map(|rel| rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("stylesheet"))).unwrap_or(false)
    });
    if has_external_stylesheet {
        diagnostics.push("external stylesheets (<link rel=stylesheet>) are not fetched in this milestone".to_string());
    }

    Ok(sheets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tigerweb_platform::PlatformError;
    use tigerweb_render::build_display_list;

    struct MemoryFileSystem {
        bytes: Vec<u8>,
    }

    impl FileSystem for MemoryFileSystem {
        fn read(&self, _path: &Path, _max_bytes: usize) -> Result<Vec<u8>, PlatformError> {
            Ok(self.bytes.clone())
        }
    }

    fn engine() -> Engine {
        Engine::new(EngineConfig::development(Viewport::new(800.0, 600.0)))
    }

    #[test]
    fn renders_html_with_styles_and_title() {
        let page = engine()
            .render_html(
                "<html><head><title>Demo</title><style>p { color: #ff0000; }</style></head>\
                 <body><h1>Hello</h1><p>World</p></body></html>",
                None,
                Viewport::new(800.0, 600.0),
            )
            .unwrap();
        assert_eq!(page.title.as_deref(), Some("Demo"));
        let p = page.dom.first_element_by_tag("p").unwrap();
        assert_eq!(page.styles.style(p).unwrap().color, Color::rgb(255, 0, 0));
        assert!(page.layout.len() >= 5);
        assert!(page.layout.document_height() > 0.0);
    }

    #[test]
    fn paint_produces_text() {
        let page = engine().render_html("<body><h1>Hello</h1><p>some text</p></body>", None, Viewport::new(400.0, 300.0)).unwrap();
        let list = build_display_list(&page.layout, 0.0);
        assert!(list.text_count() >= 2);
        let list = engine().paint(&page, ScrollState::default());
        assert!(list.text_count() >= 2);
    }

    #[test]
    fn external_stylesheet_is_reported_not_silently_ignored() {
        let page = engine()
            .render_html("<head><link rel=\"stylesheet\" href=\"style.css\"></head><body>x</body>", None, Viewport::new(400.0, 300.0))
            .unwrap();
        assert!(page.diagnostics.iter().any(|message| message.contains("external stylesheets")));
    }

    #[test]
    fn reflow_updates_document_width() {
        let mut page = engine().render_html("<body><div style=\"width: 50%\">x</div></body>", None, Viewport::new(800.0, 600.0)).unwrap();
        let first = page.layout.root().unwrap();
        assert_eq!(page.layout.node(first).unwrap().rect.width, 800.0);
        engine().reflow(&mut page, Viewport::new(500.0, 600.0)).unwrap();
        assert_eq!(page.layout.viewport().width, 500.0);
    }

    #[test]
    fn loads_local_files_through_platform_filesystem() {
        let page = engine()
            .load(
                &Url::parse("file:///virtual/page.html").unwrap(),
                &MemoryFileSystem { bytes: b"<title>File</title><h1>From disk</h1>".to_vec() },
            )
            .unwrap();
        assert_eq!(page.title.as_deref(), Some("File"));
    }

    #[test]
    fn base_href_is_resolved() {
        let page = engine()
            .render_html(
                "<head><base href=\"/sub/\"></head><body>x</body>",
                Some(&Url::parse("https://example.com/a/b").unwrap()),
                Viewport::new(400.0, 300.0),
            )
            .unwrap();
        assert_eq!(page.base_url.unwrap().to_string(), "https://example.com/sub/");
    }

    #[test]
    fn invalid_html_limits_are_engine_errors() {
        let mut config = EngineConfig::development(Viewport::new(400.0, 300.0));
        config.policy.limits.max_dom_depth = 4;
        let engine = Engine::new(config);
        let result = engine.render_html("<div><div><div><div><div>x</div></div></div></div></div>", None, Viewport::new(400.0, 300.0));
        assert!(matches!(result, Err(EngineError::Html(_))));
    }
}
