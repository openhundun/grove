//! Native GitHub light Markdown presentation; CSS cannot be applied to GPUI elements.
//! Palette and proportions follow github-markdown-css, with Preview typography as the base.
use crate::metrics::*;
use crate::settings::Typography;
use base64::prelude::BASE64_STANDARD;
use base64::prelude::BASE64_STANDARD_NO_PAD;
use base64::prelude::Engine as _;
use ely_core::forms::code_highlights_with;
use ely_core::forms::syntax_fenced;
use ely_core::theme::ActiveTheme as _;
use ely_core::theme::Syntax as SyntaxPalette;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::text::CodeBlock;
use gpui_kit::base::text::SelectionFormat;
use gpui_kit::base::text::TextView;
use gpui_kit::base::text::TextViewStyle;
use gpui_kit::*;
use markdown::mdast::Node;
use std::collections::HashMap;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

const FOREGROUND: u32 = 0x1f2328;
const MUTED: u32 = 0x59636e;
const LINK: u32 = 0x0969da;
const BORDER: u32 = 0xd1d9e0;
const CODE_BACKGROUND: u32 = 0xf6f8fa;
const BACKGROUND: u32 = 0xffffff;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkdownBase {
    pub workspace_root: PathBuf,
    pub document_dir: PathBuf,
}

pub(super) fn render(source: impl Into<SharedString>, typography: &Typography, base: Option<MarkdownBase>) -> impl IntoElement {
    MarkdownPreview { source: source.into(), typography: typography.clone(), base }
}

struct MarkdownPreview {
    source: SharedString,
    typography: Typography,
    base: Option<MarkdownBase>,
}

impl IntoElement for MarkdownPreview {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for MarkdownPreview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let MarkdownPreview { source, typography, base } = self;
        let initial_source = source.clone();
        let initial_base = base.clone();
        let cache = window.use_keyed_state("markdown-code-highlighter", cx, move |_, cx| MarkdownCache::new(initial_source, initial_base, cx));
        let stale = cache.read(cx).source != source || cache.read(cx).base != base || cache.read(cx).palette != cx.theme().colors.syntax;
        if stale {
            let next_source = source.clone();
            let next_base = base.clone();
            let old_images = cache.read(cx).images.clone();
            cache.update(cx, |cache, cx| *cache = MarkdownCache::new(next_source, next_base, cx));
            let new_images = cache.read(cx).images.clone();
            for old in old_images.values() {
                if !new_images.values().any(|current| current.id() == old.id()) {
                    ImageSource::Image(old.clone()).remove_asset(cx);
                }
            }
        }
        let (prepared, images, highlighter) = {
            let cached = cache.read(cx);
            (cached.prepared.clone(), cached.images.clone(), cached.highlighter.clone())
        };
        let label_style = typography.style();
        TextView::markdown("markdown-preview", prepared)
            .selectable(true)
            .selection_format(SelectionFormat::Source)
            .style(github_style(&typography))
            .refine_style(&typography.style())
            .text_color(rgb(FOREGROUND))
            .code_block_actions(move |code, _, _| div().refine_style(&label_style).text_color(rgb(MUTED)).children(code.lang().filter(|lang| !lang.is_empty())))
            .image_source(move |uri| resolve_image_source(uri, base.as_ref(), images.as_ref()))
            .shared_code_block_highlighter(highlighter)
    }
}

type CodeHighlights = Vec<(Range<usize>, HighlightStyle)>;
type CodeHighlighter = dyn Fn(&CodeBlock) -> CodeHighlights + Send + Sync;

struct MarkdownCache {
    source: SharedString,
    base: Option<MarkdownBase>,
    palette: SyntaxPalette,
    prepared: SharedString,
    images: Arc<HashMap<usize, Arc<Image>>>,
    highlighter: Arc<CodeHighlighter>,
}

impl MarkdownCache {
    fn new(source: SharedString, base: Option<MarkdownBase>, cx: &App) -> Self {
        let PreparedMarkdown { source: prepared, images, root } = prepare_markdown(&source);
        let mut highlight_map = HashMap::new();
        // Base's highlighter callback has no App parameter. Resolve ELY's
        // language-aware lexer once per source/base/palette change, then retain
        // the callback identity so native code blocks reuse their own cache.
        if let Some(root) = root.as_ref() {
            collect_code_highlights(root, &mut highlight_map, cx);
        } else if let Ok(root) = markdown::to_mdast(&prepared, &markdown::ParseOptions::gfm()) {
            collect_code_highlights(&root, &mut highlight_map, cx);
        }
        Self {
            source,
            base,
            palette: cx.theme().colors.syntax.clone(),
            prepared,
            images,
            highlighter: Arc::new(move |block| block.span.and_then(|span| highlight_map.get(&span.start)).cloned().unwrap_or_default()),
        }
    }
}

struct PreparedMarkdown {
    source: SharedString,
    images: Arc<HashMap<usize, Arc<Image>>>,
    root: Option<Node>,
}

fn prepare_markdown(source: &str) -> PreparedMarkdown {
    let Ok(root) = markdown::to_mdast(source, &markdown::ParseOptions::gfm()) else {
        return PreparedMarkdown { source: source.into(), images: Arc::new(HashMap::new()), root: None };
    };
    let mut blocks = Vec::new();
    collect_mermaid_blocks(&root, source, &mut blocks);
    let mut images = HashMap::new();
    let mut replacements = Vec::new();
    for (range, code) in blocks {
        let rendered = std::panic::catch_unwind(AssertUnwindSafe(|| mermaid_rs_renderer::render(&code)));
        let Ok(Ok(svg)) = rendered else {
            continue;
        };
        let index = images.len();
        images.insert(index, Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())));
        replacements.push((range, format!("![Mermaid diagram](grove-mermaid://{index})")));
    }
    if replacements.is_empty() {
        return PreparedMarkdown { source: source.into(), images: Arc::new(images), root: Some(root) };
    }
    replacements.sort_by_key(|left| std::cmp::Reverse(left.0.start));
    let mut prepared = source.to_owned();
    let mut changed = false;
    for (range, replacement) in replacements {
        if prepared.get(range.clone()).is_some() {
            prepared.replace_range(range, &replacement);
            changed = true;
        }
    }
    PreparedMarkdown { source: prepared.into(), images: Arc::new(images), root: if changed { None } else { Some(root) } }
}

fn collect_mermaid_blocks(node: &Node, source: &str, blocks: &mut Vec<(Range<usize>, String)>) {
    if let Node::Code(code) = node {
        if code.lang.as_deref().is_some_and(|lang| lang.trim().eq_ignore_ascii_case("mermaid"))
            && let Some(position) = &code.position
        {
            let range = position.start.offset..position.end.offset;
            if source.get(range.clone()).is_some() {
                blocks.push((range, code.value.clone()));
            }
        }
    } else if let Some(child_list) = node.children() {
        for child in child_list {
            collect_mermaid_blocks(child, source, blocks);
        }
    }
}

fn resolve_image_source(uri: &SharedUri, base: Option<&MarkdownBase>, images: &HashMap<usize, Arc<Image>>) -> ImageSource {
    let value: &str = uri.as_ref();
    if let Some(index) = strip_prefix_ignore_ascii_case(value, "grove-mermaid://").and_then(|index| index.parse::<usize>().ok()) {
        return match images.get(&index) {
            Some(image) => ImageSource::Image(image.clone()),
            None => unavailable_image_source(),
        };
    }
    if has_prefix_ignore_ascii_case(value, "data:") {
        return decode_data_url(value)
            .map(|(format, bytes)| ImageSource::Image(Arc::new(Image::from_bytes(format, bytes))))
            .unwrap_or_else(|| uri.clone().into());
    }
    if has_prefix_ignore_ascii_case(value, "http://") || has_prefix_ignore_ascii_case(value, "https://") {
        return uri.clone().into();
    }
    if has_prefix_ignore_ascii_case(value, "file://") {
        if let Some(base) = base {
            return resolve_local_image_path(value, base).map(ImageSource::from).unwrap_or_else(unavailable_image_source);
        }
        return uri.clone().into();
    }
    if has_uri_scheme(value) {
        return uri.clone().into();
    }
    match base {
        Some(base) => resolve_local_image_path(value, base).map(ImageSource::from).unwrap_or_else(unavailable_image_source),
        None => uri.clone().into(),
    }
}

type ImageLoader = dyn Fn(&mut Window, &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>>;

fn unavailable_image_source() -> ImageSource {
    let load: Arc<ImageLoader> = Arc::new(|_: &mut Window, _: &mut App| Some(Err(ImageCacheError::Asset(SharedString::from("image is unavailable")))));
    ImageSource::Custom(load)
}

fn decode_data_url(uri: &str) -> Option<(ImageFormat, Vec<u8>)> {
    let rest = strip_prefix_ignore_ascii_case(uri, "data:")?;
    let (metadata, payload) = rest.split_once(',')?;
    let mut parts = metadata.split(';');
    let mime = parts.next()?.trim().to_ascii_lowercase();
    let format = image_format_from_mime(&mime)?;
    let is_base64 = parts.any(|part| part.trim().eq_ignore_ascii_case("base64"));
    let bytes = if is_base64 {
        let decoded = percent_decode(payload);
        let compact: Vec<u8> = decoded.into_iter().filter(|byte| !byte.is_ascii_whitespace()).collect();
        BASE64_STANDARD.decode(&compact).or_else(|_| BASE64_STANDARD_NO_PAD.decode(&compact)).ok()?
    } else {
        percent_decode(payload)
    };
    Some((format, bytes))
}

fn image_format_from_mime(mime: &str) -> Option<ImageFormat> {
    match mime {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        "image/svg+xml" | "image/svg" => Some(ImageFormat::Svg),
        "image/bmp" | "image/x-ms-bmp" => Some(ImageFormat::Bmp),
        "image/tiff" | "image/tif" => Some(ImageFormat::Tiff),
        "image/ico" | "image/x-icon" | "image/vnd.microsoft.icon" => Some(ImageFormat::Ico),
        _ => None,
    }
}

fn resolve_local_image_path(uri: &str, base: &MarkdownBase) -> Option<PathBuf> {
    let root = lexical_normalize(&base.workspace_root);
    if root.as_os_str().is_empty() {
        return None;
    }
    let (is_file_url, decoded) = match strip_prefix_ignore_ascii_case(uri, "file://") {
        Some(rest) => {
            let rest = rest.split(['?', '#']).next().unwrap_or(rest);
            let rest = if rest.starts_with('/') {
                rest
            } else {
                let local = strip_prefix_ignore_ascii_case(rest, "localhost")?;
                if !local.is_empty() && !local.starts_with('/') {
                    return None;
                }
                local
            };
            let decoded = String::from_utf8(percent_decode(rest)).ok()?;
            (true, decoded)
        }
        None => {
            let raw = uri.split(['?', '#']).next().unwrap_or(uri);
            let decoded = String::from_utf8(percent_decode(raw)).ok()?;
            (false, decoded)
        }
    };
    if decoded.is_empty() {
        return None;
    }
    if is_file_url {
        let absolute = Path::new(&decoded);
        if absolute.is_absolute() {
            let normalized = lexical_normalize(absolute);
            if normalized.starts_with(&root) {
                return Some(normalized);
            }
        }
        if absolute.components().any(|component| matches!(component, Component::ParentDir)) {
            return None;
        }
        let relative = decoded.trim_start_matches('/');
        if relative.is_empty() {
            return None;
        }
        let normalized = lexical_normalize(&root.join(relative));
        return normalized.starts_with(&root).then_some(normalized);
    }
    let document_dir = lexical_normalize(&base.document_dir);
    let candidate = if let Some(relative) = decoded.strip_prefix('/') {
        let relative = relative.trim_start_matches('/');
        if relative.is_empty() {
            return None;
        }
        root.join(relative)
    } else {
        document_dir.join(&decoded)
    };
    let normalized = lexical_normalize(&candidate);
    normalized.starts_with(&root).then_some(normalized)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let ends_normal = matches!(normalized.components().next_back(), Some(Component::Normal(_)));
                let ends_root = matches!(normalized.components().next_back(), Some(Component::RootDir | Component::Prefix(_)));
                if ends_normal {
                    normalized.pop();
                } else if !ends_root {
                    normalized.push("..");
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

fn percent_decode(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    decoded
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &value[prefix.len()..])
}

fn has_prefix_ignore_ascii_case(value: &str, prefix: &str) -> bool {
    strip_prefix_ignore_ascii_case(value, prefix).is_some()
}

fn has_uri_scheme(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    if colon < 2 {
        return false;
    }
    let mut characters = value[..colon].chars();
    characters.next().is_some_and(|first| first.is_ascii_alphabetic()) && characters.all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'))
}

fn collect_code_highlights(node: &Node, highlight_map: &mut HashMap<usize, CodeHighlights>, cx: &App) {
    if let Node::Code(code) = node {
        if let Some(position) = &code.position
            && let Some(syntax) = code.lang.as_deref().and_then(syntax_fenced)
        {
            let highlight_list = code_highlights_with(&code.value, syntax, cx)
                .into_iter()
                .map(|(range, highlight)| {
                    (
                        range,
                        HighlightStyle {
                            color: Some(highlight.color),
                            background_color: highlight.background,
                            font_weight: highlight.weight,
                            ..Default::default()
                        },
                    )
                })
                .collect();
            highlight_map.insert(position.start.offset, highlight_list);
        }
    } else if let Some(child_list) = node.children() {
        for child in child_list {
            collect_code_highlights(child, highlight_map, cx);
        }
    }
}

fn github_style(typography: &Typography) -> TextViewStyle {
    let font_size = typography.font_size;
    let inline_code = StyleRefinement::default()
        .font_family(typography.font_family.clone())
        .text_size(px(font_size))
        .font_weight(FontWeight(f32::from(typography.font_weight)))
        .bg(rgb(CODE_BACKGROUND))
        .text_color(rgb(FOREGROUND))
        .rounded(px(RADIUS_LG))
        .px(px(font_size * 0.4))
        .py(px(font_size * 0.2));
    let mut code_block = typography
        .style()
        .bg(rgb(CODE_BACKGROUND))
        .text_color(rgb(FOREGROUND))
        .border_0()
        .rounded(px(RADIUS_LG))
        .p(px(SPACE_4))
        .pt(px(font_size * typography.leading() + SPACE_4))
        .whitespace_nowrap();
    // The native actions hook supplies each code block's stable element id,
    // allowing its no-wrap content to scroll horizontally without a WebView.
    code_block.overflow.x = Some(Overflow::Scroll);
    let mut table = typography.style().bg(rgb(BACKGROUND)).border_1().border_color(rgb(BORDER)).rounded(px(RADIUS_LG));
    table.overflow.x = Some(Overflow::Scroll);

    TextViewStyle::default()
        .with_dark(false)
        .with_foreground(rgb(FOREGROUND).into())
        .with_muted_foreground(rgb(MUTED).into())
        .with_link(rgb(LINK).into())
        .with_selection(rgba(0x0969da40).into())
        .with_border(rgb(BORDER).into())
        .with_code_background(rgb(CODE_BACKGROUND).into())
        .with_paragraph_gap(rems(1.))
        .with_heading(move |level| {
            let scale = match level {
                1 => 2.,
                2 => 1.5,
                3 => 1.25,
                4 => 1.,
                5 => 0.875,
                _ => 0.85,
            };
            let mut heading = StyleRefinement::default()
                .text_size(px(font_size * scale))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.25))
                .mb(px(font_size));
            if level <= 2 {
                heading = heading.border_b_1().border_color(rgb(BORDER)).pb(px(font_size * scale * 0.3));
            }
            heading
        })
        .with_inline_code_style(inline_code)
        .with_code_block(code_block)
        .with_blockquote_style(
            StyleRefinement::default()
                .text_color(rgb(MUTED))
                .border_l(px(font_size * 0.25))
                .border_color(rgb(BORDER))
                .px(px(font_size)),
        )
        .with_list_style(StyleRefinement::default().text_color(rgb(FOREGROUND)))
        .with_table(table)
        .with_table_head(StyleRefinement::default().bg(rgb(BACKGROUND)).font_weight(FontWeight::SEMIBOLD))
        .with_table_cell(StyleRefinement::default().px(px(SPACE_3)).py(px(SPACE_1_5)).border_color(rgb(BORDER)))
}

#[cfg(test)]
mod tests {
    use super::MarkdownBase;
    use super::decode_data_url;
    use super::prepare_markdown;
    use super::resolve_local_image_path;
    use gpui_kit::ImageFormat;
    use std::path::PathBuf;

    #[test]
    fn mermaid_fence_becomes_image() {
        let prepared = prepare_markdown("# Title\n\n```mermaid\nflowchart LR\n    A --> B\n```\n\nAfter");
        assert_eq!(prepared.source.as_ref(), "# Title\n\n![Mermaid diagram](grove-mermaid://0)\n\nAfter");
        assert_eq!(prepared.images.len(), 1);
        let image = prepared.images.get(&0).unwrap();
        assert_eq!(image.format(), ImageFormat::Svg);
        assert!(image.bytes().starts_with(b"<svg"));
    }

    #[test]
    fn unrelated_code_fence_remains() {
        let source = "```rust\nfn main() {}\n```";
        let prepared = prepare_markdown(source);
        assert_eq!(prepared.source.as_ref(), source);
        assert!(prepared.images.is_empty());
    }

    #[test]
    fn multiple_mermaid_fences_become_numbered_images() {
        let source = "```mermaid\nflowchart LR\nA --> B\n```\n\nBetween\n\n```mermaid\nsequenceDiagram\nAlice->>Bob: Hi\n```";
        let prepared = prepare_markdown(source);
        assert_eq!(prepared.source.as_ref(), "![Mermaid diagram](grove-mermaid://0)\n\nBetween\n\n![Mermaid diagram](grove-mermaid://1)");
        assert_eq!(prepared.images.len(), 2);
        assert_eq!(prepared.images.get(&0).unwrap().format(), ImageFormat::Svg);
        assert_eq!(prepared.images.get(&1).unwrap().format(), ImageFormat::Svg);
    }

    #[test]
    fn invalid_mermaid_fence_remains_as_code() {
        let source = "```mermaid\nnotMermaid\nA --> B\n```";
        let prepared = prepare_markdown(source);
        assert_eq!(prepared.source.as_ref(), source);
        assert!(prepared.images.is_empty());
    }

    #[test]
    fn data_urls_decode_supported_images() {
        let (format, bytes) = decode_data_url("data:image/png;base64,iVBORw0KGgo=").unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\n".to_vec());
        let (format, bytes) = decode_data_url("data:image/svg+xml,%3Csvg%3E%3C/svg%3E").unwrap();
        assert_eq!(format, ImageFormat::Svg);
        assert_eq!(bytes, b"<svg></svg>".to_vec());
        assert!(decode_data_url("data:text/plain;base64,aGVsbG8=").is_none());
        assert!(decode_data_url("data:image/png;base64,not*base64").is_none());
    }

    #[test]
    fn local_paths_stay_inside_workspace() {
        let workspace_root = std::env::temp_dir().join("grove-markdown-workspace");
        let document_dir = workspace_root.join("docs");
        let base = MarkdownBase { workspace_root: workspace_root.clone(), document_dir: document_dir.clone() };
        assert_eq!(resolve_local_image_path("images/a%20b.png?raw=1#top", &base), Some(document_dir.join("images").join("a b.png")));
        assert_eq!(resolve_local_image_path("/assets/logo.png", &base), Some(workspace_root.join("assets").join("logo.png")));
        assert_eq!(resolve_local_image_path("./images/../logo.png", &base), Some(document_dir.join("logo.png")));
        assert_eq!(resolve_local_image_path("../../secret.png", &base), None);
        assert_eq!(resolve_local_image_path("/../secret.png", &base), None);
        if cfg!(unix) {
            let unix_base = MarkdownBase { workspace_root: PathBuf::from("/workspace"), document_dir: PathBuf::from("/workspace/docs") };
            assert_eq!(
                resolve_local_image_path("file:///workspace/assets/a%20b.png#frag", &unix_base),
                Some(PathBuf::from("/workspace/assets/a b.png"))
            );
            assert_eq!(resolve_local_image_path("file:///../secret.png", &unix_base), None);
        }
    }
}
