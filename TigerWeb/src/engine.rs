//! High-level engine facade used by applications and tests.

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use tigerweb_core::{Color, ImageData, LimitExceeded, LimitKind, ResourceLimits, Viewport};
use tigerweb_css::{parse_stylesheet, resolve_styles, CssError, StyledDocument, Stylesheet};
use tigerweb_dom::Dom;
use tigerweb_html::{find_base_href, find_title, parse_html, HtmlError};
use tigerweb_layout::{layout_document_with_images, LayoutError, LayoutTree, ScrollState};
use tigerweb_net::{HttpClient, NetError};
use tigerweb_platform::{file_url_to_path, FileSystem, PlatformError};
use tigerweb_render::{build_display_list_with_background, rasterize, BitmapFont, DisplayList, Surface};
use tigerweb_security::{redact_url, Policy, SecurityError};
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

/// The kind of subresource fetched for a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Stylesheet,
    Image,
}

/// A successfully fetched subresource. Bytes are retained even when this
/// milestone cannot yet decode or paint the resource, so later stages and
/// hosts can inspect exactly what was loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedResource {
    pub url: Url,
    pub kind: ResourceKind,
    pub content_type: Option<String>,
    pub bytes: Arc<[u8]>,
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
    /// Successfully fetched subresources, in discovery order. Failed resources
    /// are reported in `diagnostics` and never abort the document.
    pub resources: Vec<FetchedResource>,
    /// Decoded images keyed by the originating `<img>` element.
    pub images: HashMap<tigerweb_dom::NodeId, Arc<ImageData>>,
    pub viewport: Viewport,
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("url", &self.url)
            .field("title", &self.title)
            .field("viewport", &self.viewport)
            .field("nodes", &self.dom.node_count())
            .field("resources", &self.resources.len())
            .field("images", &self.images.len())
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
        self.render_document(html, url, viewport, None)
    }

    /// Parses, styles and lays out `html`. With a fetcher, subresources are
    /// fetched and external stylesheets join the cascade in document order.
    /// Failed or oversized subresources are isolated in `diagnostics`.
    fn render_document(
        &self,
        html: &str,
        url: Option<&Url>,
        viewport: Viewport,
        fetcher: Option<&dyn ResourceFetcher>,
    ) -> Result<Page, EngineError> {
        let limits = self.limits();
        let parsed = parse_html(html, limits)?;
        let mut diagnostics: Vec<String> =
            parsed.diagnostics.iter().map(|diagnostic| format!("HTML @{}: {}", diagnostic.offset, diagnostic.message)).collect();

        let base_url =
            url.and_then(|url| find_base_href(&parsed.dom).and_then(|href| url.resolve(&href).ok()).or_else(|| Some(url.clone())));
        let mut session = fetcher.map(|fetcher| ResourceSession::new(fetcher, limits));
        let mut images = HashMap::new();
        let mut decoded_image_bytes = 0usize;
        let sheets = collect_document_resources(
            &parsed.dom,
            base_url.as_ref(),
            limits,
            &mut diagnostics,
            &mut session,
            &mut images,
            &mut decoded_image_bytes,
        );
        let resources = session.map(ResourceSession::finish).unwrap_or_default();
        let sheet_refs: Vec<&Stylesheet> = sheets.iter().collect();
        let styles = resolve_styles(&parsed.dom, &sheet_refs, limits)?;
        let layout = layout_document_with_images(&parsed.dom, &styles, &images, viewport, &self.font, limits)?;

        let title = find_title(&parsed.dom);

        Ok(Page { url: url.cloned(), base_url, dom: parsed.dom, styles, layout, title, diagnostics, resources, images, viewport })
    }

    /// Re-run layout after a viewport change. Parsing and styling are reused.
    pub fn reflow(&self, page: &mut Page, viewport: Viewport) -> Result<(), EngineError> {
        page.layout = layout_document_with_images(&page.dom, &page.styles, &page.images, viewport, &self.font, self.limits())?;
        page.viewport = viewport;
        Ok(())
    }

    /// Fetch and render a URL (`http`, `https` or `file`).
    ///
    /// Subresources are fetched synchronously on the calling thread so a host
    /// can run the whole load on a worker; the desktop application uses
    /// `load_async`, which keeps this work off its UI thread.
    pub fn load(&self, url: &Url, filesystem: &dyn FileSystem) -> Result<Page, EngineError> {
        self.config.policy.check_url(url)?;
        let viewport = self.config.viewport;

        match url.scheme() {
            "file" => {
                let path = file_url_to_path(url)?;
                let bytes = filesystem.read(&path, self.limits().max_document_bytes)?;
                let html = String::from_utf8_lossy(&bytes).into_owned();
                let resources = DocumentResources { engine: self, filesystem };
                self.render_document(&html, Some(url), viewport, Some(&resources))
            }
            "http" | "https" => {
                let response = self.http.get(url)?;
                if !response.is_success() {
                    return Err(EngineError::HttpStatus {
                        status: response.status,
                        reason: response.reason,
                        url: redact_url(response.url.as_ref().unwrap_or(url)),
                    });
                }
                if let Some(content_type) = &response.content_type {
                    if !content_type.is_html() && !content_type.mime.starts_with("text/") {
                        return Err(EngineError::UnsupportedContentType(content_type.mime.clone()));
                    }
                }
                let final_url = response.url.clone().unwrap_or_else(|| url.clone());
                let html = response.text_lossy();
                let resources = DocumentResources { engine: self, filesystem };
                self.render_document(&html, Some(&final_url), viewport, Some(&resources))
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

/// Fetches one subresource. Implementations are deliberately blocking; hosts
/// run a complete document load on a worker thread (the desktop app uses
/// `Engine::load_async`), keeping network waits off the UI thread.
trait ResourceFetcher {
    fn fetch(&self, url: &Url, kind: ResourceKind, max_bytes: usize) -> Result<FetchedResource, EngineError>;
}

struct DocumentResources<'a> {
    engine: &'a Engine,
    filesystem: &'a dyn FileSystem,
}

impl ResourceFetcher for DocumentResources<'_> {
    fn fetch(&self, url: &Url, kind: ResourceKind, max_bytes: usize) -> Result<FetchedResource, EngineError> {
        self.engine.policy().check_url(url)?;
        match url.scheme() {
            "file" => {
                let path = file_url_to_path(url)?;
                let bytes = self.filesystem.read(&path, max_bytes)?;
                Ok(FetchedResource { url: url.clone(), kind, content_type: None, bytes: bytes.into() })
            }
            "http" | "https" => {
                let response = self.engine.http.get(url)?;
                if !response.is_success() {
                    return Err(EngineError::HttpStatus {
                        status: response.status,
                        reason: response.reason,
                        url: redact_url(response.url.as_ref().unwrap_or(url)),
                    });
                }
                if response.body.len() > max_bytes {
                    return Err(EngineError::Limit(LimitExceeded::new(LimitKind::ResponseBytes, max_bytes, response.body.len())));
                }
                Ok(FetchedResource {
                    url: response.url.unwrap_or_else(|| url.clone()),
                    kind,
                    content_type: response.content_type.map(|content_type| content_type.mime),
                    bytes: response.body.into(),
                })
            }
            scheme => Err(EngineError::UnsupportedScheme(scheme.to_string())),
        }
    }
}

/// Per-document subresource budget. It also caps attempted fetches so a page
/// full of failing URLs cannot cause unbounded work.
struct ResourceSession<'a> {
    fetcher: &'a dyn ResourceFetcher,
    limits: &'a ResourceLimits,
    resources: Vec<FetchedResource>,
    total_bytes: usize,
    attempts: usize,
    exhausted: bool,
}

impl<'a> ResourceSession<'a> {
    fn new(fetcher: &'a dyn ResourceFetcher, limits: &'a ResourceLimits) -> Self {
        ResourceSession { fetcher, limits, resources: Vec::new(), total_bytes: 0, attempts: 0, exhausted: false }
    }

    fn fetch(&mut self, url: &Url, kind: ResourceKind, max_bytes: usize) -> Result<FetchedResource, String> {
        if self.exhausted {
            return Err("subresource budget is exhausted".to_string());
        }
        if self.attempts >= self.limits.max_subresources {
            self.exhausted = true;
            return Err(format!("subresource limit exceeded (limit {})", self.limits.max_subresources));
        }
        self.attempts += 1;

        let resource = self.fetcher.fetch(url, kind, max_bytes).map_err(|err| err.to_string())?;
        let total = self.total_bytes.saturating_add(resource.bytes.len());
        if total > self.limits.max_total_subresource_bytes {
            self.exhausted = true;
            return Err(format!(
                "total subresource byte limit exceeded (limit {}, observed {total})",
                self.limits.max_total_subresource_bytes
            ));
        }
        self.total_bytes = total;
        self.resources.push(resource.clone());
        Ok(resource)
    }

    fn finish(self) -> Vec<FetchedResource> {
        self.resources
    }
}

/// Collects inline and external stylesheets in document order, fetching image
/// bytes as it goes. The returned order is the cascade order: later sheets win
/// ties at equal specificity and origin.
fn collect_document_resources(
    dom: &Dom,
    base_url: Option<&Url>,
    limits: &ResourceLimits,
    diagnostics: &mut Vec<String>,
    session: &mut Option<ResourceSession<'_>>,
    images: &mut HashMap<tigerweb_dom::NodeId, Arc<ImageData>>,
    decoded_image_bytes: &mut usize,
) -> Vec<Stylesheet> {
    let mut sheets = Vec::new();
    let mut total_css = 0usize;

    for node in dom.descendants(dom.document()) {
        let Some(tag) = dom.tag_name(node) else {
            continue;
        };
        match tag {
            "style" => {
                if let Some(content_type) = dom.attr(node, "type") {
                    if !content_type.eq_ignore_ascii_case("text/css") {
                        continue;
                    }
                }
                let css = dom.text_content(node);
                total_css = total_css.saturating_add(css.len());
                if total_css > limits.max_css_bytes {
                    diagnostics.push(format!(
                        "inline stylesheet skipped: CSS byte limit exceeded (limit {}, observed {total_css})",
                        limits.max_css_bytes
                    ));
                    continue;
                }
                match parse_stylesheet(&css, limits) {
                    Ok(sheet) => {
                        for diagnostic in &sheet.diagnostics {
                            diagnostics.push(format!("CSS @{}: {}", diagnostic.offset, diagnostic.message));
                        }
                        sheets.push(sheet);
                    }
                    Err(err) => diagnostics.push(format!("inline stylesheet skipped: {err}")),
                }
            }
            "link" => {
                if !is_stylesheet_link(dom, node) {
                    continue;
                }
                let Some(href) = dom.attr(node, "href") else {
                    continue;
                };
                let Some(base) = base_url else {
                    diagnostics.push("external stylesheets cannot be fetched without a document URL".to_string());
                    continue;
                };
                let url = match base.resolve(href) {
                    Ok(url) => url,
                    Err(err) => {
                        diagnostics.push(format!("external stylesheet {href:?} has an invalid URL: {err}"));
                        continue;
                    }
                };
                let remaining = limits.max_css_bytes.saturating_sub(total_css);
                if remaining == 0 {
                    diagnostics.push(format!("external stylesheet {} skipped: CSS byte limit reached", redact_url(&url)));
                    continue;
                }
                let Some(session) = session.as_mut() else {
                    diagnostics.push(format!("external stylesheet {} was not fetched (no resource loader)", redact_url(&url)));
                    continue;
                };
                let resource = match session.fetch(&url, ResourceKind::Stylesheet, remaining) {
                    Ok(resource) => resource,
                    Err(err) => {
                        diagnostics.push(format!("external stylesheet {}: {err}", redact_url(&url)));
                        continue;
                    }
                };
                total_css = total_css.saturating_add(resource.bytes.len());
                let css = String::from_utf8_lossy(&resource.bytes);
                match parse_stylesheet(&css, limits) {
                    Ok(sheet) => {
                        for diagnostic in &sheet.diagnostics {
                            diagnostics.push(format!("CSS @{}: {}", diagnostic.offset, diagnostic.message));
                        }
                        sheets.push(sheet);
                    }
                    Err(err) => diagnostics.push(format!("external stylesheet {}: {err}", redact_url(&url))),
                }
            }
            "img" => {
                let Some(src) = dom.attr(node, "src") else {
                    continue;
                };
                let Some(base) = base_url else {
                    diagnostics.push("images cannot be fetched without a document URL".to_string());
                    continue;
                };
                let url = match base.resolve(src) {
                    Ok(url) => url,
                    Err(err) => {
                        diagnostics.push(format!("image {src:?} has an invalid URL: {err}"));
                        continue;
                    }
                };
                let Some(session) = session.as_mut() else {
                    diagnostics.push(format!("image {} was not fetched (no resource loader)", redact_url(&url)));
                    continue;
                };
                match session.fetch(&url, ResourceKind::Image, limits.max_response_bytes) {
                    Ok(resource) => match decode_png(&resource.bytes, limits) {
                        Ok(image) => {
                            let decoded = image.pixels().len();
                            let total = decoded_image_bytes.saturating_add(decoded);
                            if total > limits.max_decoded_image_bytes {
                                diagnostics.push(format!(
                                    "image {} skipped: decoded image byte limit exceeded (limit {}, observed {total})",
                                    redact_url(&url),
                                    limits.max_decoded_image_bytes
                                ));
                            } else {
                                *decoded_image_bytes = total;
                                images.insert(node, Arc::new(image));
                            }
                        }
                        Err(err) => diagnostics.push(format!("image {}: {err}", redact_url(&url))),
                    },
                    Err(err) => diagnostics.push(format!("image {}: {err}", redact_url(&url))),
                }
            }
            _ => {}
        }
    }

    sheets
}

/// Decode the PNG formats the engine currently supports. The response byte
/// limit bounds the compressed input; `max_image_pixels` and the caller's
/// decoded-byte budget bound expansion.
fn decode_png(bytes: &[u8], limits: &ResourceLimits) -> Result<ImageData, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|err| format!("invalid PNG: {err}"))?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    let pixels = (width as usize).checked_mul(height as usize).ok_or_else(|| "PNG dimensions overflow".to_string())?;
    if pixels > limits.max_image_pixels {
        return Err(format!("image pixel limit exceeded (limit {}, observed {pixels})", limits.max_image_pixels));
    }
    let decoded_bytes = pixels.saturating_mul(4);
    if decoded_bytes > limits.max_decoded_image_bytes {
        return Err(format!("decoded image byte limit exceeded (limit {}, observed {decoded_bytes})", limits.max_decoded_image_bytes));
    }

    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).map_err(|err| format!("cannot decode PNG: {err}"))?;
    let data = &buffer[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut rgba = Vec::with_capacity(pixels.saturating_mul(4));
            for pixel in data.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            rgba
        }
        png::ColorType::Grayscale => {
            let mut rgba = Vec::with_capacity(pixels.saturating_mul(4));
            for &value in data {
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
            rgba
        }
        png::ColorType::GrayscaleAlpha => {
            let mut rgba = Vec::with_capacity(pixels.saturating_mul(4));
            for pixel in data.chunks_exact(2) {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
            rgba
        }
        png::ColorType::Indexed => return Err("indexed PNG was not expanded".to_string()),
    };
    ImageData::from_rgba(width, height, rgba).ok_or_else(|| "decoded PNG has invalid dimensions".to_string())
}

fn is_stylesheet_link(dom: &Dom, node: tigerweb_dom::NodeId) -> bool {
    dom.attr(node, "rel").map(|rel| rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("stylesheet"))).unwrap_or(false)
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
