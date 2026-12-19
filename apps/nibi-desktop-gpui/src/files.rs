//! 工作区文件面板：本地目录浏览、文本/图片预览与文本保存。

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{Image, ImageFormat};

use crate::attachments::AttachmentPreview;
use crate::model::format_attachment_bytes;

pub const MAX_TEXT_PREVIEW_BYTES: u64 = 256 * 1024;
pub const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
}

impl FileEntry {
    pub fn size_label(&self) -> String {
        if self.is_dir {
            "目录".to_owned()
        } else {
            format_attachment_bytes(self.size_bytes)
        }
    }
}

pub fn is_within_root(path: &Path, root: &Path) -> bool {
    let (Ok(root), Ok(path)) = (fs::canonicalize(root), fs::canonicalize(path)) else {
        return false;
    };
    path.starts_with(root)
}

pub fn list_directory(dir: &Path, root: &Path) -> Result<Vec<FileEntry>, String> {
    let root_canon = fs::canonicalize(root).map_err(|error| format!("读取工作区失败：{error}"))?;
    let dir_canon = fs::canonicalize(dir).map_err(|error| format!("读取目录失败：{error}"))?;
    if !dir_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let read_dir = fs::read_dir(&dir_canon).map_err(|error| format!("读取目录失败：{error}"))?;
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        let metadata = if file_type.is_symlink() {
            if !is_within_root(&path, root) {
                continue;
            }
            match fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            }
        } else {
            match item.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            }
        };
        let is_dir = metadata.is_dir();
        entries.push(FileEntry {
            name,
            path,
            is_dir,
            size_bytes: if is_dir { 0 } else { metadata.len() },
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

pub fn parent_directory(dir: &Path, root: &Path) -> Option<PathBuf> {
    let root_canon = fs::canonicalize(root).ok()?;
    let dir_canon = fs::canonicalize(dir).ok()?;
    if !dir_canon.starts_with(&root_canon) || dir_canon == root_canon {
        return None;
    }
    dir_canon
        .parent()
        .filter(|parent| parent.starts_with(&root_canon))
        .map(Path::to_path_buf)
}

pub fn relative_label(path: &Path, root: &Path) -> String {
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path_canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match path_canon.strip_prefix(&root_canon) {
        Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path_canon.display().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMentionFile {
    pub relative: String,
    pub is_dir: bool,
}

/// 递归列出工作区内的文件与目录（相对路径、`/` 分隔），用于 composer `@` 文件提及。
/// 限制条目数并跳过常见的大目录；目录条目不影响扫描其后代。
pub fn list_workspace_files(root: &Path, limit: usize) -> Vec<WorkspaceMentionFile> {
    const SKIP_DIRS: &[&str] = &[
        ".git",
        ".nibi",
        ".cache",
        ".venv",
        "venv",
        "__pycache__",
        "node_modules",
        "target",
        ".next",
        "dist",
        "build",
    ];
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut out = Vec::new();
    let mut stack = vec![(root_canon.clone(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        if out.len() >= limit || depth > 8 {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        let mut children = Vec::new();
        for entry in entries {
            if out.len() >= limit {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.is_empty() {
                continue;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let is_dir = if file_type.is_symlink() {
                if !is_within_root(&path, root) {
                    continue;
                }
                fs::metadata(&path).is_ok_and(|meta| meta.is_dir())
            } else {
                file_type.is_dir()
            };
            if is_dir && SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            out.push(WorkspaceMentionFile {
                relative: relative.clone(),
                is_dir,
            });
            if is_dir {
                children.push((path, relative, depth + 1));
            }
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn guess_image_mime(path: &Path) -> Option<&'static str> {
    match extension_lower(path).as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "tiff" | "tif" => Some("image/tiff"),
        "ico" => Some("image/ico"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn guess_text_mime(path: &Path) -> Option<&'static str> {
    match extension_lower(path).as_str() {
        "md" | "markdown" => Some("text/markdown"),
        "json" => Some("application/json"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "js" | "mjs" | "cjs" => Some("text/javascript"),
        "ts" | "tsx" | "jsx" => Some("text/plain"),
        "xml" => Some("application/xml"),
        "yaml" | "yml" => Some("application/yaml"),
        "toml" => Some("application/toml"),
        "rs" | "py" | "sh" | "txt" | "log" | "csv" | "tsv" => Some("text/plain"),
        _ => None,
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return true;
    }
    if bytes.is_empty() {
        return false;
    }
    let control = bytes
        .iter()
        .filter(|byte| **byte < 0x09 || (**byte > 0x0d && **byte < 0x20))
        .count();
    control * 20 > bytes.len()
}

#[derive(Debug, Clone)]
pub struct FilePreview {
    pub preview: AttachmentPreview,
    pub editable: bool,
    pub mime: String,
    pub size_bytes: u64,
}

impl FilePreview {
    pub fn size_label(&self) -> String {
        format_attachment_bytes(self.size_bytes)
    }

    pub fn text_content(&self) -> Option<&str> {
        match &self.preview {
            AttachmentPreview::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

pub fn read_file_preview(path: &Path, root: &Path) -> Result<FilePreview, String> {
    if !is_within_root(path, root) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let metadata = fs::metadata(path).map_err(|error| format!("读取文件失败：{error}"))?;
    if metadata.is_dir() {
        return Err("这是一个目录。".to_owned());
    }
    let size_bytes = metadata.len();
    if let Some(image_mime) = guess_image_mime(path) {
        let Some(format) = ImageFormat::from_mime_type(image_mime) else {
            return Ok(FilePreview {
                preview: AttachmentPreview::Unsupported {
                    message: format!("暂不支持内嵌预览 {image_mime} 图片。"),
                },
                editable: false,
                mime: image_mime.to_owned(),
                size_bytes,
            });
        };
        if size_bytes > MAX_IMAGE_PREVIEW_BYTES {
            return Ok(FilePreview {
                preview: AttachmentPreview::Unsupported {
                    message: format!(
                        "图片过大（{}，上限 {}），未内嵌预览。",
                        format_attachment_bytes(size_bytes),
                        format_attachment_bytes(MAX_IMAGE_PREVIEW_BYTES)
                    ),
                },
                editable: false,
                mime: image_mime.to_owned(),
                size_bytes,
            });
        }
        let bytes = fs::read(path).map_err(|error| format!("读取文件失败：{error}"))?;
        if bytes.is_empty() {
            return Err("文件内容为空。".to_owned());
        }
        return Ok(FilePreview {
            preview: AttachmentPreview::Image {
                image: Arc::new(Image::from_bytes(format, bytes)),
                mime: image_mime.to_owned(),
                total_bytes: size_bytes,
            },
            editable: false,
            mime: image_mime.to_owned(),
            size_bytes,
        });
    }
    let file = File::open(path).map_err(|error| format!("读取文件失败：{error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_TEXT_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取文件失败：{error}"))?;
    let truncated = bytes.len() as u64 > MAX_TEXT_PREVIEW_BYTES;
    if truncated {
        bytes.truncate(MAX_TEXT_PREVIEW_BYTES as usize);
    }
    if looks_binary(&bytes) {
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "该文件".to_owned());
        return Ok(FilePreview {
            preview: AttachmentPreview::Unsupported {
                message: format!(
                    "{label}（{}）疑似二进制文件，暂不支持内嵌预览。",
                    format_attachment_bytes(size_bytes)
                ),
            },
            editable: false,
            mime: "application/octet-stream".to_owned(),
            size_bytes,
        });
    }
    let mime = guess_text_mime(path).unwrap_or("text/plain").to_owned();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(FilePreview {
        preview: AttachmentPreview::Text {
            text,
            shown_bytes: bytes.len() as u64,
            total_bytes: size_bytes,
            truncated,
        },
        editable: !truncated,
        mime,
        size_bytes,
    })
}

pub fn create_text_file(path: &Path, root: &Path) -> Result<(), String> {
    let Some(name) = path.file_name() else {
        return Err("文件名不能为空。".to_owned());
    };
    if name.is_empty() {
        return Err("文件名不能为空。".to_owned());
    }
    let parent = path.parent().ok_or_else(|| "缺少父目录。".to_owned())?;
    let root_canon = fs::canonicalize(root).map_err(|error| format!("读取工作区失败：{error}"))?;
    let parent_canon =
        fs::canonicalize(parent).map_err(|error| format!("读取目录失败：{error}"))?;
    if !parent_canon.starts_with(&root_canon) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let target = parent_canon.join(name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    options
        .open(&target)
        .map(|_| ())
        .map_err(|error| format!("新建文件失败：{error}"))
}

pub fn save_text_file(path: &Path, root: &Path, content: &str) -> Result<(), String> {
    if !is_within_root(path, root) {
        return Err("路径不在当前工作区内。".to_owned());
    }
    let metadata = fs::metadata(path).map_err(|error| format!("保存文件失败：{error}"))?;
    if metadata.is_dir() {
        return Err("不能保存到目录。".to_owned());
    }
    fs::write(path, content.as_bytes()).map_err(|error| format!("保存文件失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_TEXT_PREVIEW_BYTES, create_text_file, is_within_root, list_directory,
        list_workspace_files, parent_directory, read_file_preview, relative_label, save_text_file,
    };
    use crate::attachments::AttachmentPreview;
    use gpui_kit::ImageFormat;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-files-{label}-{}-{suffix}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    #[test]
    fn lists_directories_first_and_navigates_within_root() {
        let root = temp_root("list");
        fs::create_dir_all(root.join("sub")).expect("mkdir");
        fs::write(root.join("a.txt"), b"alpha").expect("write");
        fs::write(root.join("B.md"), b"# beta").expect("write");
        let entries = list_directory(&root, &root).expect("list");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "sub");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "a.txt");
        assert_eq!(entries[1].size_label(), "5 B");
        assert_eq!(entries[2].name, "B.md");
        let sub = root.join("sub");
        assert!(is_within_root(&sub, &root));
        assert_eq!(
            parent_directory(&sub, &root).map(|path| fs::canonicalize(path).expect("canon")),
            Some(fs::canonicalize(&root).expect("canon"))
        );
        assert!(parent_directory(&root, &root).is_none());
        assert_eq!(relative_label(&root, &root), ".");
        assert_eq!(relative_label(&root.join("sub"), &root), "sub");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creates_new_files_only_inside_root() {
        let root = temp_root("create");
        let target = root.join("new.md");
        create_text_file(&target, &root).expect("create");
        assert_eq!(fs::read_to_string(&target).expect("read"), "");
        assert!(create_text_file(&target, &root).is_err());
        assert!(create_text_file(&root.join("..").join("outside.txt"), &root).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_workspace_mention_files_and_skips_heavy_dirs() {
        let root = temp_root("mentions");
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::create_dir_all(root.join("node_modules/pkg")).expect("mkdir");
        fs::write(root.join("src/main.rs"), b"fn main() {}").expect("write");
        fs::write(root.join("README.md"), b"# readme").expect("write");
        let entries = list_workspace_files(&root, 100);
        let relative: Vec<&str> = entries
            .iter()
            .map(|entry| entry.relative.as_str())
            .collect();
        assert!(relative.contains(&"src"));
        assert!(relative.contains(&"src/main.rs"));
        assert!(relative.contains(&"README.md"));
        assert!(!relative.iter().any(|path| path.contains("node_modules")));
        assert!(
            entries
                .iter()
                .find(|entry| entry.relative == "src")
                .is_some_and(|entry| entry.is_dir)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn previews_text_images_binary_and_saves_text() {
        let root = temp_root("preview");
        let text_path = root.join("note.md");
        fs::write(&text_path, b"# title\nbody").expect("write");
        let preview = read_file_preview(&text_path, &root).expect("preview");
        assert!(preview.editable);
        assert_eq!(preview.mime, "text/markdown");
        assert_eq!(preview.text_content(), Some("# title\nbody"));
        save_text_file(&text_path, &root, "# changed").expect("save");
        assert_eq!(fs::read_to_string(&text_path).expect("read"), "# changed");
        assert!(save_text_file(&root.join("..").join("outside.txt"), &root, "x").is_err());

        let binary_path = root.join("blob.bin");
        fs::write(&binary_path, [0u8, 1, 2, 3]).expect("write");
        let binary = read_file_preview(&binary_path, &root).expect("binary preview");
        assert!(!binary.editable);
        match binary.preview {
            AttachmentPreview::Unsupported { message } => assert!(message.contains("二进制")),
            other => panic!("unexpected preview: {other:?}"),
        }

        let image_path = root.join("pixel.png");
        fs::write(
            &image_path,
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        )
        .expect("write");
        let image = read_file_preview(&image_path, &root).expect("image preview");
        assert!(!image.editable);
        match image.preview {
            AttachmentPreview::Image { image, mime, .. } => {
                assert_eq!(image.format, ImageFormat::Png);
                assert_eq!(mime, "image/png");
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let big_path = root.join("big.txt");
        fs::write(&big_path, vec![b'a'; MAX_TEXT_PREVIEW_BYTES as usize + 16]).expect("write");
        let big = read_file_preview(&big_path, &root).expect("big preview");
        assert!(!big.editable);
        match big.preview {
            AttachmentPreview::Text {
                shown_bytes,
                truncated,
                ..
            } => {
                assert_eq!(shown_bytes, MAX_TEXT_PREVIEW_BYTES);
                assert!(truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
