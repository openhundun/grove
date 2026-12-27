//! Filesystem adapter: discovery and bounded reads only; no mutation API exists.
use grove_core::data::FileContent;
use grove_core::data::ImageData;
use grove_core::data::ImageFormat;
use grove_platform::canonicalize_path;
use std::fs;
use std::io::Cursor;
use std::io::Read;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;

pub fn image_format(file: &Path) -> Option<ImageFormat> {
    let extension = file.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("png") {
        Some(ImageFormat::Png)
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some(ImageFormat::Jpeg)
    } else if extension.eq_ignore_ascii_case("gif") {
        Some(ImageFormat::Gif)
    } else if extension.eq_ignore_ascii_case("webp") {
        Some(ImageFormat::WebP)
    } else if extension.eq_ignore_ascii_case("svg") {
        Some(ImageFormat::Svg)
    } else if extension.eq_ignore_ascii_case("bmp") {
        Some(ImageFormat::Bmp)
    } else if extension.eq_ignore_ascii_case("tif") || extension.eq_ignore_ascii_case("tiff") {
        Some(ImageFormat::Tiff)
    } else if extension.eq_ignore_ascii_case("ico") {
        Some(ImageFormat::Ico)
    } else if ["pbm", "pgm", "ppm", "pam", "pnm"].iter().any(|candidate| extension.eq_ignore_ascii_case(candidate)) {
        Some(ImageFormat::Pnm)
    } else {
        None
    }
}

pub fn within(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = canonicalize_path(root).map_err(|error| error.to_string())?;
    let path = canonicalize_path(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !path.starts_with(&root) {
        return Err("Path is outside this workspace".into());
    }
    Ok(path)
}

pub fn relative(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.components().any(|part| !matches!(part, Component::Normal(_))) {
        return Err("Expected a repository-relative file path".into());
    }
    Ok(())
}

pub fn read_file(root: &Path, worktree: &Path, file: &Path) -> FileContent {
    if let Err(error) = relative(file) {
        return FileContent::Unavailable(error);
    }
    let path = match within(root, &worktree.join(file)) {
        Ok(path) => path,
        Err(error) => return FileContent::Unavailable(error),
    };
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => return FileContent::Unavailable(error.to_string()),
    };
    if !metadata.is_file() {
        return FileContent::Unavailable("Not a regular file; directory and submodule contents are not opened as text".into());
    }
    if let Some(format) = image_format(file) {
        if metadata.len() > MAX_IMAGE_BYTES {
            return FileContent::Unavailable("Image exceeds the 32 MiB image preview limit".into());
        }
        let byte_list = match fs::File::open(&path).and_then(|file| {
            let mut byte_list = Vec::new();
            file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut byte_list)?;
            Ok(byte_list)
        }) {
            Ok(byte_list) => byte_list,
            Err(error) => return FileContent::Unavailable(error.to_string()),
        };
        if byte_list.len() as u64 > MAX_IMAGE_BYTES {
            return FileContent::Unavailable("Image exceeds the 32 MiB image preview limit".into());
        }
        return image_content(format, byte_list);
    }
    if metadata.len() > MAX_TEXT_BYTES {
        return FileContent::Unavailable("File exceeds the 2 MiB text preview limit".into());
    }
    match fs::File::open(path).and_then(|file| {
        let mut byte_list = Vec::new();
        file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut byte_list)?;
        Ok(byte_list)
    }) {
        Ok(byte_list) => content(byte_list),
        Err(error) => FileContent::Unavailable(error.to_string()),
    }
}

pub fn content(byte_list: Vec<u8>) -> FileContent {
    if byte_list.len() as u64 > MAX_TEXT_BYTES {
        return FileContent::Unavailable("Content exceeds the 2 MiB text preview limit".into());
    }
    if byte_list.contains(&0) {
        return FileContent::Binary;
    }
    match String::from_utf8(byte_list) {
        Ok(text) => FileContent::Text(Arc::from(text)),
        Err(_) => FileContent::Binary,
    }
}

fn image_content(format: ImageFormat, byte_list: Vec<u8>) -> FileContent {
    let (width, height) = if format == ImageFormat::Svg {
        svg_dimensions(&byte_list)
    } else {
        let reader = match image::ImageReader::new(Cursor::new(&byte_list)).with_guessed_format() {
            Ok(reader) => reader,
            Err(error) => return FileContent::Unavailable(format!("Unreadable {} image: {error}", format.label())),
        };
        match reader.into_dimensions() {
            Ok((width, height)) => (Some(width), Some(height)),
            Err(error) => return FileContent::Unavailable(format!("Unreadable {} image: {error}", format.label())),
        }
    };
    if let (Some(width), Some(height)) = (width, height)
        && (width as u64) * (height as u64) > MAX_IMAGE_PIXELS
    {
        return FileContent::Unavailable("Image exceeds the 16 megapixel preview limit".into());
    }
    let byte_len = byte_list.len() as u64;
    FileContent::Image(ImageData { format, width, height, byte_len, bytes: byte_list })
}

fn svg_dimensions(byte_list: &[u8]) -> (Option<u32>, Option<u32>) {
    let text = String::from_utf8_lossy(byte_list);
    let Some(tag) = svg_opening_tag(&text) else {
        return (None, None);
    };
    let mut width = svg_attribute(tag, "width").and_then(svg_length);
    let mut height = svg_attribute(tag, "height").and_then(svg_length);
    if (width.is_none() || height.is_none())
        && let Some((view_width, view_height)) = svg_attribute(tag, "viewBox").and_then(svg_view_box)
    {
        width = width.or(Some(view_width));
        height = height.or(Some(view_height));
    }
    (width, height)
}

fn svg_opening_tag(text: &str) -> Option<&str> {
    let start = text.find("<svg")? + 4;
    let remainder = &text[start..];
    let boundary = remainder.as_bytes().first().copied().unwrap_or(b'>');
    if !(boundary.is_ascii_whitespace() || matches!(boundary, b'>' | b'/')) {
        return None;
    }
    let mut quote = None;
    for (index, byte) in remainder.bytes().enumerate() {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => return Some(&remainder[..index]),
            None => {}
        }
    }
    None
}

fn svg_attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let byte_list = attributes.as_bytes();
    let mut index = 0;
    while index < byte_list.len() {
        while index < byte_list.len() && (byte_list[index].is_ascii_whitespace() || byte_list[index] == b'/') {
            index += 1;
        }
        let name_start = index;
        while index < byte_list.len() && !byte_list[index].is_ascii_whitespace() && !matches!(byte_list[index], b'=' | b'/' | b'>') {
            index += 1;
        }
        let attribute_name = &attributes[name_start..index];
        while index < byte_list.len() && byte_list[index].is_ascii_whitespace() {
            index += 1;
        }
        if index == byte_list.len() || byte_list[index] != b'=' {
            continue;
        }
        index += 1;
        while index < byte_list.len() && byte_list[index].is_ascii_whitespace() {
            index += 1;
        }
        if index == byte_list.len() {
            return None;
        }
        let (value_start, value_end);
        if matches!(byte_list[index], b'"' | b'\'') {
            let quote = byte_list[index];
            index += 1;
            value_start = index;
            while index < byte_list.len() && byte_list[index] != quote {
                index += 1;
            }
            value_end = index;
            if index < byte_list.len() {
                index += 1;
            }
        } else {
            value_start = index;
            while index < byte_list.len() && !byte_list[index].is_ascii_whitespace() && !matches!(byte_list[index], b'/' | b'>') {
                index += 1;
            }
            value_end = index;
        }
        if attribute_name.eq_ignore_ascii_case(name) {
            return Some(&attributes[value_start..value_end]);
        }
    }
    None
}

fn svg_length(value: &str) -> Option<u32> {
    svg_dimension(svg_number(value)?)
}

fn svg_dimension(number: f64) -> Option<u32> {
    if number > 0.0 && number <= u32::MAX as f64 { Some(number.round() as u32) } else { None }
}

fn svg_number(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.len() >= 2 && value.is_char_boundary(value.len() - 2) && value[value.len() - 2..].eq_ignore_ascii_case("px") {
        return svg_number(&value[..value.len() - 2]);
    }
    let end = value
        .char_indices()
        .find(|(_, character)| !character.is_ascii_digit() && !matches!(character, '.' | '+' | '-' | 'e' | 'E'))
        .map_or(value.len(), |(index, _)| index);
    value[..end].parse::<f64>().ok().filter(|number| number.is_finite())
}

fn svg_view_box(value: &str) -> Option<(u32, u32)> {
    let mut number_iter = value
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(svg_number);
    number_iter.next()??;
    number_iter.next()??;
    let width = svg_dimension(number_iter.next()??)?;
    let height = svg_dimension(number_iter.next()??)?;
    Some((width, height))
}

pub fn repository_candidates(root: &Path, ignored_path_list: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let root = canonicalize_path(root).map_err(|error| error.to_string())?;
    let mut candidate_list = Vec::new();
    let mut warning_list = Vec::new();
    let mut pending_list = vec![root.clone()];
    while let Some(path) = pending_list.pop() {
        if ignored_path_list.iter().any(|ignored| path.starts_with(ignored)) {
            continue;
        }
        let is_repository = path.join(".git").exists();
        if is_repository {
            candidate_list.push(path.clone());
        }
        if is_repository && path != root {
            continue;
        }
        let entry_list = match fs::read_dir(&path) {
            Ok(entry_list) => entry_list,
            Err(error) => {
                warning_list.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        for entry in entry_list {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    warning_list.push(error.to_string());
                    continue;
                }
            };
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(_) => continue,
            };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if matches!(
                name.as_ref(),
                ".git" | "node_modules" | "target" | "vendor" | ".venv" | "venv" | "build" | "dist" | ".idea" | ".cache" | "__pycache__"
            ) {
                continue;
            }
            if name.starts_with('.') && !matches!(name.as_ref(), ".agents" | ".worktrees" | ".worktree") {
                continue;
            }
            pending_list.push(entry.path());
        }
    }
    candidate_list.sort();
    Ok((candidate_list, warning_list))
}
