//! `marginalia --clip <url>`: saves a web article as an EPUB, without the
//! page's clutter but with its photos, charts, diagrams and tables.
//!
//! Readability (the algorithm behind Firefox's reader view) finds the article;
//! `xhtml` keeps its readable structure, `pictures` makes the images
//! e-ink friendly, and `epub` packs the result. Articles land in the books
//! folder's `articles/` subfolder, which the library shows as "Web articles".

mod epub;
mod pictures;
mod xhtml;

use anyhow::Context;
use dom_smoothie::{Config, Readability};
use pictures::Pictures;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;
use xhtml::Converter;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Many sites refuse unfamiliar clients for their pages; this is an ordinary desktop browser's.
const PAGE_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
/// Image servers such as Wikimedia's throttle look-alike browsers but welcome
/// tools that say what they are.
const PICTURE_USER_AGENT: &str = "Marginalia/0.1 (e-ink article clipper)";
const DEFAULT_LANGUAGE: &str = "en";
const MAX_FILE_STEM_CHARS: usize = 60;

/// Clips `url` into `out_dir`; returns the EPUB's path.
pub fn clip(url: &str, out_dir: &Path) -> anyhow::Result<PathBuf> {
    let page_url = Url::parse(url).with_context(|| format!("{url} is not a web address"))?;
    let page_agent = ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).user_agent(PAGE_USER_AGENT).build();
    let html = fetch_page(&page_agent, page_url.as_str())?;

    // Classes tell page furniture (share bars, edit links) apart; see `xhtml`.
    let config = Config { keep_classes: true, ..Config::default() };
    let readability = Readability::new(html, Some(page_url.as_str()), Some(config))?;
    let extracted = readability.extract().context("could not find an article on that page")?;
    let metadata = &extracted.metadata;

    let picture_agent = ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).user_agent(PICTURE_USER_AGENT).build();
    let mut pictures = Pictures::new(picture_agent);
    let mut body = String::new();
    let mut converter = Converter::new(page_url.clone(), &mut pictures);
    converter.convert_children(&extracted.root(), &mut body);
    // Some sites keep the lead image outside the article text; use it if the text has none.
    if converter.picture_count == 0 {
        if let Some(lead) = metadata.image.as_deref() {
            let mut lead_html = String::new();
            converter.figure(lead, &mut lead_html);
            body.insert_str(0, &lead_html);
        }
    }

    let title = if metadata.title.trim().is_empty() { page_url.host_str().unwrap_or("Article").to_owned() } else { metadata.title.trim().to_owned() };
    let byline = [metadata.byline.as_deref(), metadata.site_name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let language = metadata.lang.as_deref().filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LANGUAGE);

    std::fs::create_dir_all(out_dir)?;
    let path = unused_path(out_dir, &file_stem(&title));
    let article = epub::Article { title: &title, byline: &byline, source_url: page_url.as_str(), language, body: &body, pictures: &pictures.stored };
    epub::write(&article, &path)?;
    println!("clipped \"{title}\" with {} picture(s)", pictures.stored.len());
    Ok(path)
}

fn fetch_page(agent: &ureq::Agent, url: &str) -> anyhow::Result<String> {
    let response = agent.get(url).call().with_context(|| format!("downloading {url}"))?;
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_PAGE_BYTES).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A readable file name from the title: lowercase words joined by dashes.
fn file_stem(title: &str) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut stem = String::new();
    for word in words {
        if stem.chars().count() + word.chars().count() > MAX_FILE_STEM_CHARS {
            break;
        }
        if !stem.is_empty() {
            stem.push('-');
        }
        stem.push_str(&word);
    }
    if stem.is_empty() { "article".into() } else { stem }
}

/// `dir/stem.epub`, or `stem-2.epub` and so on if that is taken.
fn unused_path(dir: &Path, stem: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.epub"));
    let mut counter = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{counter}.epub"));
        counter += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_come_from_titles() {
        assert_eq!(file_stem("Why E-Ink? A 2025 Review: Part 1"), "why-e-ink-a-2025-review-part-1");
        assert_eq!(file_stem("!!!"), "article");
    }
}
