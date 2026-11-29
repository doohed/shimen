//! Fetch a URL and turn whatever comes back into a `Document`.

use anyhow::Result;
use reqwest::blocking::Client;
use url::Url;

use crate::document::{self, Document, ParseOptions};
use crate::images::{self, ImageState};
use crate::net::{self, Body};

pub struct Loaded {
    /// Final URL after redirects.
    pub url: Url,
    pub doc: Document,
    pub images: Vec<ImageState>,
    /// Images still to download: (index, URL).
    pub jobs: Vec<(usize, String)>,
}

pub enum Opened {
    Page(Box<Loaded>),
    /// Not displayable here (PDF, archive…): the content type.
    External(String),
}

pub fn open(client: &Client, url: &Url, opts: &ParseOptions, load_images: bool) -> Result<Opened> {
    let page = net::fetch_page(client, url)?;
    let name = page
        .url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    let (doc, image) = match page.body {
        Body::Html(html) => (document::parse(&html, &page.url, opts), None),
        Body::Text(text) => {
            let html = format!("<title>{}</title><pre>{}</pre>", escape(&name), escape(&text));
            (document::parse(&html, &page.url, opts), None)
        }
        Body::Markdown(md) => {
            let html = format!("<title>{}</title>{}", escape(&name), markdown_to_html(&md));
            (document::parse(&html, &page.url, opts), None)
        }
        Body::Image(bytes) => {
            let html = format!("<title>{}</title><img src=\"{}\">", escape(&name), escape(page.url.as_str()));
            (document::parse(&html, &page.url, opts), Some(images::decode(&bytes)))
        }
        Body::Other(ctype) => return Ok(Opened::External(ctype)),
    };
    let (mut states, mut jobs) = images::plan(&doc, load_images);
    if let Some(img) = image {
        // Already downloaded: no need to fetch it again.
        jobs.clear();
        if let Some(first) = states.first_mut() {
            *first = img;
        }
    }
    Ok(Opened::Page(Box::new(Loaded { url: page.url, doc, images: states, jobs })))
}

/// GitHub-flavored Markdown to HTML. Raw HTML in the source is kept.
fn markdown_to_html(md: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser};
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    // Checkboxes would be dropped with the other form controls: show them as text.
    let events = Parser::new_ext(md, opts).map(|ev| match ev {
        Event::TaskListMarker(done) => Event::Text(if done { "[x] " } else { "[ ] " }.into()),
        ev => ev,
    });
    let mut html = String::with_capacity(md.len() * 3 / 2);
    pulldown_cmark::html::push_html(&mut html, events);
    html
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
