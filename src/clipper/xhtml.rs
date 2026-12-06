//! Turns the article Readability extracted into clean XHTML for the EPUB.
//!
//! Only structure worth reading survives: paragraphs, headings, lists, quotes,
//! code, tables and figures. Links keep their text, scripts and widgets go, and
//! every picture (`img`, `picture`, inline `svg` charts) is handed to a
//! `PictureSink`, which stores it in the book and names the file to point at.

use dom_smoothie::dom_query::NodeRef;
use url::Url;

/// Receives the article's pictures; returns the file name inside the EPUB, or
/// `None` to leave the picture out (unreachable, unreadable, or an icon).
pub trait PictureSink {
    fn add_url(&mut self, url: &str) -> Option<String>;
    fn add_svg(&mut self, markup: &str) -> Option<String>;
}

/// Kept as they are.
const KEPT_TAGS: &[&str] = &[
    "p", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "ul", "ol", "li", "pre", "code", "em", "i", "strong", "b", "figure",
    "figcaption", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "sup", "sub", "dl", "dt", "dd", "cite", "q",
];
/// Containers that separate blocks; written as `div`.
const BLOCK_CONTAINERS: &[&str] = &["div", "section", "article", "main", "header", "details", "summary", "center", "address"];
/// Dropped with everything inside.
const DROPPED_TAGS: &[&str] = &[
    "script", "style", "noscript", "iframe", "button", "form", "input", "select", "textarea", "nav", "aside", "footer", "template",
    "object", "embed", "video", "audio", "canvas", "source", "link", "meta",
];
/// Elements whose class mentions one of these are page furniture, not article:
/// edit links, share bars, newsletter boxes, citation markers.
const JUNK_CLASS_HINTS: &[&str] = &["editsection", "share", "social", "newsletter", "subscribe", "promo", "advert", "related", "reference", "noprint"];
/// Widest image version worth downloading from a `srcset`; the panel is 1404 px wide.
const MAX_SRCSET_WIDTH: u32 = 2400;

pub struct Converter<'a> {
    base: Url,
    pictures: &'a mut dyn PictureSink,
    pub picture_count: usize,
}

impl<'a> Converter<'a> {
    pub fn new(base: Url, pictures: &'a mut dyn PictureSink) -> Self {
        Self { base, pictures, picture_count: 0 }
    }

    pub fn convert_children(&mut self, node: &NodeRef, out: &mut String) {
        for child in node.children() {
            self.convert(&child, out);
        }
    }

    fn convert(&mut self, node: &NodeRef, out: &mut String) {
        if node.is_text() {
            escape_into(&node.text(), out);
            return;
        }
        if !node.is_element() {
            return;
        }
        if is_junk(node) {
            return;
        }
        let name = node.node_name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        match name.as_str() {
            "img" => self.picture(&image_candidates(node), out),
            "picture" => {
                let candidates: Vec<String> = descendants_named(node, &["img", "source"]).iter().flat_map(image_candidates).collect();
                self.picture(&candidates, out);
            }
            "svg" => self.inline_svg(node, out),
            "br" | "hr" => {
                out.push('<');
                out.push_str(&name);
                out.push_str("/>");
            }
            name if DROPPED_TAGS.contains(&name) => {}
            name if KEPT_TAGS.contains(&name) => self.wrapped(name, node, out),
            name if BLOCK_CONTAINERS.contains(&name) => self.wrapped("div", node, out),
            // Links, spans and unknown inline elements: keep just their content.
            _ => self.convert_children(node, out),
        }
    }

    fn wrapped(&mut self, tag: &str, node: &NodeRef, out: &mut String) {
        out.push('<');
        out.push_str(tag);
        out.push('>');
        self.convert_children(node, out);
        out.push_str("</");
        out.push_str(tag);
        out.push('>');
    }

    /// A stand-alone picture, such as the page's lead image.
    pub fn figure(&mut self, url: &str, out: &mut String) {
        let mut picture = String::new();
        self.picture(&[url.to_owned()], &mut picture);
        if !picture.is_empty() {
            out.push_str("<figure>");
            out.push_str(&picture);
            out.push_str("</figure>");
        }
    }

    /// Tries each candidate URL (best first) until one downloads.
    fn picture(&mut self, candidates: &[String], out: &mut String) {
        let file = candidates.iter().filter_map(|candidate| self.base.join(candidate).ok()).find_map(|url| self.pictures.add_url(url.as_str()));
        if let Some(file) = file {
            self.image_tag(&file, out);
        }
    }

    fn inline_svg(&mut self, node: &NodeRef, out: &mut String) {
        let mut markup = node.html().to_string();
        // HTML parsing drops the namespace that standalone SVG needs.
        if !markup.contains("xmlns=") {
            markup = markup.replacen("<svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"", 1);
        }
        if let Some(file) = self.pictures.add_svg(&markup) {
            self.image_tag(&file, out);
        }
    }

    fn image_tag(&mut self, file: &str, out: &mut String) {
        self.picture_count += 1;
        out.push_str("<img src=\"");
        escape_into(file, out);
        out.push_str("\" alt=\"\"/>");
    }
}

fn is_junk(node: &NodeRef) -> bool {
    node.attr("class").is_some_and(|classes| {
        let classes = classes.to_ascii_lowercase();
        JUNK_CLASS_HINTS.iter().any(|hint| classes.contains(hint))
    })
}

/// URLs an `img` or `source` offers, best first: the largest reasonable
/// `srcset` entry, then `src` (including the lazy-loading variants).
fn image_candidates(node: &NodeRef) -> Vec<String> {
    let mut candidates = Vec::new();
    for attribute in ["srcset", "data-srcset"] {
        if let Some(best) = node.attr(attribute).and_then(|set| best_srcset_entry(&set)) {
            candidates.push(best);
        }
    }
    for attribute in ["src", "data-src", "data-original", "data-lazy-src"] {
        if let Some(value) = node.attr(attribute).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty() && !v.starts_with("data:")) {
            candidates.push(value);
        }
    }
    candidates
}

/// Picks from `url 640w, url 1280w` (or `2x` densities) the widest entry not
/// above `MAX_SRCSET_WIDTH`, else the narrowest.
fn best_srcset_entry(set: &str) -> Option<String> {
    let mut entries: Vec<(u32, String)> = set
        .split(',')
        .filter_map(|entry| {
            let mut parts = entry.split_whitespace();
            let url = parts.next()?.to_owned();
            let descriptor = parts.next().unwrap_or("1x");
            let width = match descriptor.strip_suffix('w') {
                Some(width) => width.parse().ok()?,
                // Densities: treat 1x as a typical 800 px image.
                None => (descriptor.trim_end_matches('x').parse::<f32>().ok()? * 800.0) as u32,
            };
            Some((width, url))
        })
        .collect();
    entries.sort_by_key(|(width, _)| *width);
    let fitting = entries.iter().rev().find(|(width, _)| *width <= MAX_SRCSET_WIDTH);
    fitting.or(entries.first()).map(|(_, url)| url.clone())
}

fn descendants_named<'n>(node: &NodeRef<'n>, names: &[&str]) -> Vec<NodeRef<'n>> {
    node.descendants()
        .into_iter()
        .filter(|d| d.is_element() && d.node_name().is_some_and(|n| names.contains(&n.to_ascii_lowercase().as_str())))
        .collect()
}

pub fn escape_into(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters are not allowed in XML.
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dom_smoothie::dom_query::Document;

    #[derive(Default)]
    struct FakePictures {
        urls: Vec<String>,
        svgs: usize,
    }

    impl PictureSink for FakePictures {
        fn add_url(&mut self, url: &str) -> Option<String> {
            if url.contains("broken") {
                return None;
            }
            self.urls.push(url.to_owned());
            Some(format!("images/{}.png", self.urls.len()))
        }

        fn add_svg(&mut self, markup: &str) -> Option<String> {
            assert!(markup.contains("xmlns=\"http://www.w3.org/2000/svg\""));
            self.svgs += 1;
            Some("images/chart.png".into())
        }
    }

    #[test]
    fn keeps_structure_and_pictures_and_drops_clutter() {
        let html = r#"<div id="root"><h2>Results</h2>
            <p>Sales <a href="/x">rose</a> &amp; <span>fell</span>.</p>
            <figure><picture><source srcset="a-640.webp 640w, a-1600.webp 1600w, a-4000.webp 4000w"><img src="broken.jpg"></picture>
            <figcaption>Figure 1</figcaption></figure>
            <svg viewBox="0 0 10 10"><rect width="5" height="5"/></svg>
            <button>Share</button><script>track()</script><div class="share-bar">Tweet</div><sup class="reference">[1]</sup>
            <table><tr><td>1</td></tr></table></div>"#;
        let document = Document::from(html);
        let root = document.select("#root").nodes()[0].clone();
        let mut pictures = FakePictures::default();
        let mut out = String::new();
        let mut converter = Converter::new(Url::parse("https://example.com/news/story").unwrap(), &mut pictures);
        converter.convert_children(&root, &mut out);
        assert_eq!(converter.picture_count, 2);
        assert!(out.contains("<h2>Results</h2>"));
        assert!(out.contains("<p>Sales rose &amp; fell.</p>"));
        assert!(out.contains("<figcaption>Figure 1</figcaption>"));
        assert!(out.contains("<table><tbody><tr><td>1</td></tr></tbody></table>"), "{out}");
        assert!(!out.contains("Share") && !out.contains("track") && !out.contains("Tweet") && !out.contains("[1]"));
        assert_eq!(pictures.urls, ["https://example.com/news/a-1600.webp"]);
        assert_eq!(pictures.svgs, 1);
    }

    #[test]
    fn srcset_prefers_the_widest_reasonable_version() {
        assert_eq!(best_srcset_entry("s.jpg 300w, m.jpg 1200w, xl.jpg 3000w").as_deref(), Some("m.jpg"));
        assert_eq!(best_srcset_entry("only-huge.jpg 5000w").as_deref(), Some("only-huge.jpg"));
        assert_eq!(best_srcset_entry("a.png 1x, b.png 2x").as_deref(), Some("b.png"));
    }
}
