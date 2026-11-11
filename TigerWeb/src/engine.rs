//! High-level engine facade used by applications and tests.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use tigerweb_core::{Color, ImageData, LimitExceeded, LimitKind, ResourceLimits, Viewport};
use tigerweb_css::{parse_stylesheet, resolve_styles, CssError, StyledDocument, Stylesheet};
use tigerweb_dom::Dom;
use tigerweb_html::{find_base_href, find_title, parse_html, HtmlError};
use tigerweb_layout::{layout_document_with_images, LayoutError, LayoutHit, LayoutTree, ScrollState};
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    Stylesheet,
    Image,
}

impl ResourceKind {
    fn label(self) -> &'static str {
        match self {
            ResourceKind::Stylesheet => "external stylesheet",
            ResourceKind::Image => "image",
        }
    }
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

/// A clickable hyperlink found under a document-space point.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkHit {
    /// The `<a>` element that owns the hit text or replaced box.
    pub anchor: tigerweb_dom::NodeId,
    /// The DOM node whose layout box was hit (text node, image, or block).
    pub node: tigerweb_dom::NodeId,
    /// The exact painted rectangle in document coordinates.
    pub rect: tigerweb_core::Rect,
    /// Fully resolved target URL.
    pub url: Url,
}

impl Page {
    /// Hit-test the laid-out document at a document-space point.
    pub fn hit_test(&self, point: tigerweb_core::Point) -> Option<LayoutHit> {
        self.layout.hit_test(point)
    }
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
        let (sheets, resources, images) = collect_page_resources(&parsed.dom, base_url.as_ref(), limits, &mut diagnostics, fetcher);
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

    /// Resolve the hyperlink under a document-space point.
    ///
    /// The hit is based on the actual layout box (including individual wrapped
    /// text lines) and walks DOM ancestors to find the nearest `<a href>`.
    pub fn link_at(&self, page: &Page, point: tigerweb_core::Point) -> Option<LinkHit> {
        let hit = page.layout.hit_test(point)?;
        let node = hit.node?;
        let anchor = std::iter::once(node)
            .chain(page.dom.ancestors(node))
            .find(|candidate| page.dom.tag_name(*candidate) == Some("a") && page.dom.attr(*candidate, "href").is_some())?;
        let href = page.dom.attr(anchor, "href")?.trim();
        if href.is_empty() {
            return None;
        }
        let url = match page.base_url.as_ref().or(page.url.as_ref()) {
            Some(base) => base.resolve(href).ok()?,
            None => Url::parse(href).ok()?,
        };
        Some(LinkHit { anchor, node, rect: hit.rect, url })
    }

    /// Return the document-space scroll offset for a fragment target.
    ///
    /// This supports `id="..."` and legacy `<a name="...">` targets. Full
    /// browser-style scrolling to invisible/positioned anchors is not part of
    /// the current layout subset.
    pub fn anchor_scroll_y(&self, page: &Page, fragment: &str) -> Option<f32> {
        let fragment = fragment.trim();
        let target = page.dom.get_element_by_id(fragment).or_else(|| {
            page.dom
                .descendants(page.dom.document())
                .find(|node| page.dom.tag_name(*node) == Some("a") && page.dom.attr(*node, "name") == Some(fragment))
        })?;
        page.layout.iter().find_map(|(_, layout)| if layout.node == Some(target) { Some(layout.rect.y.max(0.0)) } else { None })
    }

    /// Font metrics used by layout.
    pub fn font(&self) -> &BitmapFont {
        &self.font
    }
}

/// Fetches one subresource. Implementations are deliberately blocking; hosts
/// run a complete document load on a worker thread (the desktop app uses
/// `Engine::load_async`), keeping network waits off the UI thread.
trait ResourceFetcher: Sync {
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

/// Maximum concurrent subresource workers. The byte and request budgets remain
/// document-wide; this only bounds the number of blocking network/file reads.
const MAX_PARALLEL_RESOURCE_FETCHES: usize = 4;

#[derive(Clone)]
struct ResourceRequest {
    url: Url,
    kind: ResourceKind,
    max_bytes: usize,
}

enum SheetSource {
    Inline { sheet: Stylesheet, bytes: usize },
    External { request: usize, url: Url },
}

#[derive(Default)]
struct ResourcePlan {
    requests: Vec<ResourceRequest>,
    request_index: HashMap<(Url, ResourceKind), usize>,
    sheets: Vec<SheetSource>,
    images: Vec<(tigerweb_dom::NodeId, usize)>,
}

impl ResourcePlan {
    fn request(
        &mut self,
        url: &Url,
        kind: ResourceKind,
        max_bytes: usize,
        limits: &ResourceLimits,
        diagnostics: &mut Vec<String>,
    ) -> Option<usize> {
        let url = url.without_fragment();
        let key = (url.clone(), kind);
        if let Some(index) = self.request_index.get(&key) {
            return Some(*index);
        }
        if self.requests.len() >= limits.max_subresources {
            diagnostics.push(format!(
                "{} {} skipped: subresource limit exceeded (limit {})",
                kind.label(),
                redact_url(&url),
                limits.max_subresources
            ));
            return None;
        }
        let index = self.requests.len();
        self.request_index.insert(key, index);
        self.requests.push(ResourceRequest { url, kind, max_bytes });
        Some(index)
    }
}

/// Collect subresource requests in document order, then fetch the unique URLs
/// on a small worker pool. Results are reassembled in discovery order so CSS
/// cascade order and `Page::resources` remain deterministic.
fn collect_page_resources(
    dom: &Dom,
    base_url: Option<&Url>,
    limits: &ResourceLimits,
    diagnostics: &mut Vec<String>,
    fetcher: Option<&dyn ResourceFetcher>,
) -> (Vec<Stylesheet>, Vec<FetchedResource>, HashMap<tigerweb_dom::NodeId, Arc<ImageData>>) {
    let mut plan = ResourcePlan::default();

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
                if css.len() > limits.max_css_bytes {
                    diagnostics.push(format!(
                        "inline stylesheet skipped: CSS byte limit exceeded (limit {}, observed {})",
                        limits.max_css_bytes,
                        css.len()
                    ));
                    continue;
                }
                match parse_stylesheet(&css, limits) {
                    Ok(sheet) => {
                        for diagnostic in &sheet.diagnostics {
                            diagnostics.push(format!("CSS @{}: {}", diagnostic.offset, diagnostic.message));
                        }
                        plan.sheets.push(SheetSource::Inline { sheet, bytes: css.len() });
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
                if fetcher.is_none() {
                    diagnostics.push(format!("external stylesheet {} was not fetched (no resource loader)", redact_url(&url)));
                    continue;
                }
                let Some(request) = plan.request(&url, ResourceKind::Stylesheet, limits.max_css_bytes, limits, diagnostics) else {
                    continue;
                };
                plan.sheets.push(SheetSource::External { request, url });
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
                if fetcher.is_none() {
                    diagnostics.push(format!("image {} was not fetched (no resource loader)", redact_url(&url)));
                    continue;
                }
                let Some(request) = plan.request(&url, ResourceKind::Image, limits.max_response_bytes, limits, diagnostics) else {
                    continue;
                };
                plan.images.push((node, request));
            }
            _ => {}
        }
    }

    let outcomes = match fetcher {
        Some(fetcher) if !plan.requests.is_empty() => fetch_requests_parallel(fetcher, &plan.requests),
        _ => Vec::new(),
    };

    let mut accepted: Vec<Option<Arc<FetchedResource>>> = vec![None; plan.requests.len()];
    let mut total_bytes = 0usize;
    let mut exhausted = false;
    for (index, outcome) in outcomes.into_iter().enumerate() {
        let request = &plan.requests[index];
        match outcome {
            Ok(resource) => {
                if exhausted {
                    diagnostics.push(format!(
                        "{} {} skipped: subresource budget is exhausted",
                        request.kind.label(),
                        redact_url(&request.url)
                    ));
                    continue;
                }
                let next_total = total_bytes.saturating_add(resource.bytes.len());
                if next_total > limits.max_total_subresource_bytes {
                    exhausted = true;
                    diagnostics.push(format!(
                        "{} {} skipped: total subresource byte limit exceeded (limit {}, observed {next_total})",
                        request.kind.label(),
                        redact_url(&request.url),
                        limits.max_total_subresource_bytes
                    ));
                    continue;
                }
                total_bytes = next_total;
                accepted[index] = Some(Arc::new(resource));
            }
            Err(err) => diagnostics.push(format!("{} {}: {err}", request.kind.label(), redact_url(&request.url))),
        }
    }

    let resources: Vec<FetchedResource> =
        accepted.iter().filter_map(|resource| resource.as_ref()).map(|resource| (**resource).clone()).collect();
    let mut sheets = Vec::new();
    let mut total_css = 0usize;
    let mut parsed_external: HashMap<usize, Result<Stylesheet, String>> = HashMap::new();
    for source in plan.sheets {
        match source {
            SheetSource::Inline { sheet, bytes } => {
                total_css = total_css.saturating_add(bytes);
                if total_css > limits.max_css_bytes {
                    diagnostics.push(format!(
                        "inline stylesheet skipped: CSS byte limit exceeded (limit {}, observed {total_css})",
                        limits.max_css_bytes
                    ));
                    continue;
                }
                sheets.push(sheet);
            }
            SheetSource::External { request, url } => {
                let Some(resource) = accepted.get(request).and_then(Option::as_ref).cloned() else {
                    continue;
                };
                let bytes = resource.bytes.len();
                total_css = total_css.saturating_add(bytes);
                if total_css > limits.max_css_bytes {
                    diagnostics.push(format!(
                        "external stylesheet {} skipped: CSS byte limit exceeded (limit {}, observed {total_css})",
                        redact_url(&url),
                        limits.max_css_bytes
                    ));
                    continue;
                }
                let parsed = parsed_external.entry(request).or_insert_with(|| {
                    let css = String::from_utf8_lossy(&resource.bytes);
                    parse_stylesheet(&css, limits).map_err(|err| err.to_string())
                });
                match parsed {
                    Ok(sheet) => {
                        for diagnostic in &sheet.diagnostics {
                            diagnostics.push(format!("CSS @{}: {}", diagnostic.offset, diagnostic.message));
                        }
                        sheets.push(sheet.clone());
                    }
                    Err(err) => diagnostics.push(format!("external stylesheet {}: {err}", redact_url(&url))),
                }
            }
        }
    }

    let mut images = HashMap::new();
    let mut decoded_image_bytes = 0usize;
    let mut image_cache: HashMap<usize, Result<Arc<ImageData>, String>> = HashMap::new();
    for (node, request) in plan.images {
        let Some(resource) = accepted.get(request).and_then(Option::as_ref) else {
            continue;
        };
        let request_url = plan.requests[request].url.clone();
        let result = image_cache
            .entry(request)
            .or_insert_with(|| match decode_png(&resource.bytes, limits) {
                Ok(image) => {
                    let decoded = image.pixels().len();
                    let total = decoded_image_bytes.saturating_add(decoded);
                    if total > limits.max_decoded_image_bytes {
                        let message =
                            format!("decoded image byte limit exceeded (limit {}, observed {total})", limits.max_decoded_image_bytes);
                        diagnostics.push(format!("image {}: {message}", redact_url(&request_url)));
                        Err(message)
                    } else {
                        decoded_image_bytes = total;
                        Ok(Arc::new(image))
                    }
                }
                Err(err) => {
                    diagnostics.push(format!("image {}: {err}", redact_url(&request_url)));
                    Err(err)
                }
            })
            .clone();
        if let Ok(image) = result {
            images.insert(node, image);
        }
    }

    (sheets, resources, images)
}

fn fetch_requests_parallel(fetcher: &dyn ResourceFetcher, requests: &[ResourceRequest]) -> Vec<Result<FetchedResource, String>> {
    if requests.is_empty() {
        return Vec::new();
    }
    if requests.len() == 1 {
        let request = &requests[0];
        return vec![fetcher.fetch(&request.url, request.kind, request.max_bytes).map_err(|err| err.to_string())];
    }
    let slots: Vec<Option<Result<FetchedResource, String>>> = (0..requests.len()).map(|_| None).collect();
    let results = Mutex::new(slots);
    let next = AtomicUsize::new(0);
    let workers = requests.len().clamp(1, MAX_PARALLEL_RESOURCE_FETCHES);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= requests.len() {
                    break;
                }
                let request = &requests[index];
                let result = fetcher.fetch(&request.url, request.kind, request.max_bytes).map_err(|err| err.to_string());
                let mut guard = match results.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard[index] = Some(result);
            });
        }
    });

    results
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .into_iter()
        .map(|result| result.unwrap_or_else(|| Err("resource fetch worker ended unexpectedly".to_string())))
        .collect()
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
    fn link_hit_testing_uses_text_geometry_and_resolves_relative_urls() {
        let engine = engine();
        let page = engine
            .render_html(
                "<body><p>before <a href=\"../next.html\">next link</a> after</p></body>",
                Some(&Url::parse("https://example.com/dir/page.html").unwrap()),
                Viewport::new(400.0, 300.0),
            )
            .unwrap();
        let line = page
            .layout
            .iter()
            .find_map(|(_, node)| match &node.kind {
                tigerweb_layout::LayoutKind::Text { lines } => lines.iter().find(|line| line.text.contains("next link")).cloned(),
                _ => None,
            })
            .expect("link text line");
        let point = tigerweb_core::Point::new(line.rect.x + 1.0, line.rect.y + line.rect.height / 2.0);
        let hit = engine.link_at(&page, point).expect("link hit");
        assert_eq!(hit.url.to_string(), "https://example.com/next.html");
        assert_eq!(hit.rect, line.rect);
        assert_eq!(page.dom.tag_name(hit.anchor), Some("a"));
        assert!(engine.link_at(&page, tigerweb_core::Point::new(395.0, 295.0)).is_none());
    }

    #[test]
    fn anchor_targets_have_a_document_scroll_offset() {
        let page = engine()
            .render_html("<body><div style=\"height: 900px\"></div><h2 id=\"target\">Target</h2></body>", None, Viewport::new(400.0, 300.0))
            .unwrap();
        let offset = engine().anchor_scroll_y(&page, "target").expect("anchor offset");
        assert!(offset >= 900.0, "anchor should be below the spacer: {offset}");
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

    struct SlowFetcher {
        active: std::sync::atomic::AtomicUsize,
        peak: std::sync::atomic::AtomicUsize,
    }

    impl ResourceFetcher for SlowFetcher {
        fn fetch(&self, url: &Url, kind: ResourceKind, _max_bytes: usize) -> Result<FetchedResource, EngineError> {
            let active = self.active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(60));
            self.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            Ok(FetchedResource { url: url.clone(), kind, content_type: None, bytes: Arc::from(vec![1u8, 2, 3]) })
        }
    }

    #[test]
    fn independent_resources_are_fetched_concurrently() {
        let fetcher = SlowFetcher { active: std::sync::atomic::AtomicUsize::new(0), peak: std::sync::atomic::AtomicUsize::new(0) };
        let requests: Vec<ResourceRequest> = ["a.css", "b.css", "image.png"]
            .into_iter()
            .map(|name| ResourceRequest {
                url: Url::parse(&format!("https://example.com/{name}")).unwrap(),
                kind: if name.ends_with("css") { ResourceKind::Stylesheet } else { ResourceKind::Image },
                max_bytes: 1024,
            })
            .collect();
        let results = fetch_requests_parallel(&fetcher, &requests);
        assert_eq!(results.len(), 3);
        assert!(results.iter().all(Result::is_ok));
        assert!(fetcher.peak.load(std::sync::atomic::Ordering::SeqCst) >= 2, "resource fetches did not overlap");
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
