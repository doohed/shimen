//! Local files and directories, opened through `file://` URLs.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use url::Url;

use crate::net::{Body, MAX_IMAGE_BYTES, Page};
use crate::page::escape;

/// How much of an unknown file is inspected to decide whether it's text.
const SNIFF_BYTES: u64 = 8 * 1024;

/// Turns command-line input into a `file://` URL if it names a local path.
///
/// Input that starts like a path (`/`, `./`, `../`, `~`) must exist; anything
/// else is treated as a path only when such a file exists, so `example.com`
/// still opens the website unless there's a file by that name.
pub fn path_url(input: &str) -> Result<Option<Url>> {
    let explicit = input.starts_with(['/', '.', '~']) || Path::new(input).is_absolute();
    let path = expand_home(input);
    if !path.exists() {
        if explicit {
            bail!("no such file or directory: {input}");
        }
        return Ok(None);
    }
    let path = path.canonicalize().with_context(|| format!("can't open {input}"))?;
    let url = if path.is_dir() {
        Url::from_directory_path(&path)
    } else {
        Url::from_file_path(&path)
    };
    url.map(Some).map_err(|()| anyhow!("can't open {}", path.display()))
}

fn expand_home(input: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    match input.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| input.into()),
        Some(rest) if rest.starts_with(['/', '\\']) => match home() {
            Some(h) => h.join(&rest[1..]),
            None => input.into(),
        },
        _ => input.into(),
    }
}

fn to_path(url: &Url) -> Result<PathBuf> {
    url.to_file_path().map_err(|()| anyhow!("invalid file URL: {url}"))
}

pub fn fetch_page(url: &Url) -> Result<Page> {
    let path = to_path(url)?;
    let meta = fs::metadata(&path).with_context(|| format!("could not open {}", path.display()))?;
    if meta.is_dir() {
        // A trailing slash makes relative links resolve inside the directory.
        let url = Url::from_directory_path(&path).unwrap_or_else(|()| url.clone());
        return Ok(Page { url, body: Body::Html(listing(&path)?) });
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let read_text = || -> Result<String> {
        let bytes = fs::read(&path).with_context(|| format!("could not read {}", path.display()))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let body = match ext.as_str() {
        "html" | "htm" | "xhtml" | "shtml" => Body::Html(read_text()?),
        "md" | "markdown" | "mdown" | "mkd" | "mkdn" => Body::Markdown(read_text()?),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" => Body::Image(read_image(&path)?),
        _ if is_text(&path)? => Body::Text(read_text()?),
        "" => Body::Other("binary file".into()),
        _ => Body::Other(format!(".{ext} file")),
    };
    Ok(Page { url: url.clone(), body })
}

/// Text if the first few KB contain no NUL bytes and decode as UTF-8
/// (allowing a character cut off at the end).
fn is_text(path: &Path) -> Result<bool> {
    let mut head = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(SNIFF_BYTES).read_to_end(&mut head))
        .with_context(|| format!("could not read {}", path.display()))?;
    if head.contains(&0) {
        return Ok(false);
    }
    Ok(match std::str::from_utf8(&head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && head.len() as u64 == SNIFF_BYTES,
    })
}

fn read_image(path: &Path) -> Result<Vec<u8>> {
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_IMAGE_BYTES) {
        bail!("image too large: {}", path.display());
    }
    fs::read(path).with_context(|| format!("could not read {}", path.display()))
}

/// Reads an image referenced from a local page. Errors are short captions.
pub fn fetch_image(url: &str) -> Result<Vec<u8>, String> {
    let path = Url::parse(url).ok().and_then(|u| u.to_file_path().ok()).ok_or("bad path")?;
    match fs::metadata(&path) {
        Ok(m) if m.len() > MAX_IMAGE_BYTES => Err("too large".into()),
        Ok(_) => fs::read(&path).map_err(|_| "can't read".into()),
        Err(_) => Err("not found".into()),
    }
}

/// An HTML index of a directory: folders first, then files; dotfiles hidden.
fn listing(dir: &Path) -> Result<String> {
    let mut entries: Vec<(bool, String, PathBuf)> = fs::read_dir(dir)
        .with_context(|| format!("could not list {}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // Follows symlinks, so a link to a folder sorts as a folder.
            let is_dir = e.path().is_dir();
            (!name.starts_with('.')).then(|| (is_dir, name, e.path()))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

    let title = escape(&dir.display().to_string());
    let mut html = format!("<title>{title}</title><ul>");
    if let Some(parent) = dir.parent().and_then(|p| Url::from_directory_path(p).ok()) {
        html += &format!("<li><a href=\"{}\">../</a></li>", escape(parent.as_str()));
    }
    for (is_dir, name, path) in &entries {
        let url = if *is_dir { Url::from_directory_path(path) } else { Url::from_file_path(path) };
        let Ok(url) = url else { continue };
        let slash = if *is_dir { "/" } else { "" };
        html += &format!("<li><a href=\"{}\">{}{slash}</a></li>", escape(url.as_str()), escape(name));
    }
    if entries.is_empty() {
        html += "<li><em>empty</em></li>";
    }
    html += "</ul>";
    Ok(html)
}
