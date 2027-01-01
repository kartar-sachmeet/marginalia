//! Packs one article into a minimal EPUB 3 (with an EPUB 2 table of contents,
//! which is what the reader's EPUB library reads).

use super::pictures::Picture;
use super::xhtml::escape_into;
use std::io::Write;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const CONTENT_DIR: &str = "OEBPS";
const ARTICLE_FILE: &str = "article.xhtml";

pub struct Article<'a> {
    pub title: &'a str,
    /// Author and/or site, shown under the title and used as the book's author.
    pub byline: &'a str,
    pub source_url: &'a str,
    pub language: &'a str,
    /// The article body, already clean XHTML.
    pub body: &'a str,
    pub pictures: &'a [Picture],
}

pub fn write(article: &Article, path: &std::path::Path) -> anyhow::Result<()> {
    let mut zip = ZipWriter::new(std::fs::File::create(path)?);
    // The mimetype must come first and uncompressed, so readers can sniff it.
    zip.start_file("mimetype", SimpleFileOptions::default().compression_method(CompressionMethod::Stored))?;
    zip.write_all(b"application/epub+zip")?;
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut add = |name: String, bytes: &[u8]| -> anyhow::Result<()> {
        zip.start_file(name, deflated)?;
        zip.write_all(bytes)?;
        Ok(())
    };
    add("META-INF/container.xml".into(), CONTAINER_XML.as_bytes())?;
    add(format!("{CONTENT_DIR}/content.opf"), package_document(article).as_bytes())?;
    add(format!("{CONTENT_DIR}/toc.ncx"), ncx(article).as_bytes())?;
    add(format!("{CONTENT_DIR}/nav.xhtml"), nav(article).as_bytes())?;
    add(format!("{CONTENT_DIR}/{ARTICLE_FILE}"), article_page(article).as_bytes())?;
    for picture in article.pictures {
        add(format!("{CONTENT_DIR}/{}", picture.file), &picture.bytes)?;
    }
    zip.finish()?;
    Ok(())
}

const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>
"#;

fn escaped(text: &str) -> String {
    let mut out = String::new();
    escape_into(text, &mut out);
    out
}

fn package_document(article: &Article) -> String {
    let mut images = String::new();
    for (index, picture) in article.pictures.iter().enumerate() {
        // The first picture doubles as the cover on the library card.
        let cover = if index == 0 { " properties=\"cover-image\"" } else { "" };
        images.push_str(&format!("    <item id=\"img{index}\" href=\"{}\" media-type=\"{}\"{cover}/>\n", escaped(&picture.file), picture.media_type));
    }
    let cover_meta = if article.pictures.is_empty() { "" } else { "    <meta name=\"cover\" content=\"img0\"/>\n" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.w3.org/2000/opf" version="3.0" unique-identifier="source">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="source">{url}</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:creator>{byline}</dc:creator>
    <dc:language>{language}</dc:language>
    <dc:source>{url}</dc:source>
    <meta property="dcterms:modified">{modified}</meta>
{cover_meta}  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="article" href="{ARTICLE_FILE}" media-type="application/xhtml+xml"/>
{images}  </manifest>
  <spine toc="ncx"><itemref idref="article"/></spine>
</package>
"#,
        url = escaped(article.source_url),
        title = escaped(article.title),
        byline = escaped(article.byline),
        language = escaped(article.language),
        modified = utc_timestamp(),
    )
}

fn ncx(article: &Article) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head><meta name="dtb:uid" content="{url}"/></head>
  <docTitle><text>{title}</text></docTitle>
  <navMap><navPoint id="article" playOrder="1"><navLabel><text>{title}</text></navLabel><content src="{ARTICLE_FILE}"/></navPoint></navMap>
</ncx>
"#,
        url = escaped(article.source_url),
        title = escaped(article.title),
    )
}

fn nav(article: &Article) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>{title}</title></head>
<body><nav epub:type="toc"><ol><li><a href="{ARTICLE_FILE}">{title}</a></li></ol></nav></body>
</html>
"#,
        title = escaped(article.title),
    )
}

fn article_page(article: &Article) -> String {
    let byline = if article.byline.is_empty() { String::new() } else { format!("<p><em>{}</em></p>\n", escaped(article.byline)) };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="{language}">
<head><title>{title}</title></head>
<body>
<h1>{title}</h1>
{byline}<p><em>{url}</em></p>
<hr/>
{body}
</body>
</html>
"#,
        language = escaped(article.language),
        title = escaped(article.title),
        url = escaped(article.source_url),
        body = article.body,
    )
}

/// `YYYY-MM-DDThh:mm:ssZ`, as EPUB 3 requires for `dcterms:modified`.
fn utc_timestamp() -> String {
    const SECONDS_PER_DAY: u64 = 86_400;
    let seconds = crate::library::model::now_seconds();
    let (days, time_of_day) = (seconds / SECONDS_PER_DAY, seconds % SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", time_of_day / 3600, time_of_day / 60 % 60, time_of_day % 60)
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 } as u32;
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_convert_from_days_since_1970() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_426), (2025, 12, 4));
    }

    #[test]
    fn the_written_book_opens_in_the_reader_with_its_picture() {
        let dir = std::env::temp_dir().join(format!("marginalia-clip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("article.epub");
        let gray = crate::gfx::image::GrayImage { width: 64, height: 32, pixels: vec![90; 64 * 32] };
        let png_path = dir.join("p.png");
        gray.save_png(&png_path).unwrap();
        let pictures = [Picture { file: "images/1.png".into(), media_type: "image/png", bytes: std::fs::read(&png_path).unwrap() }];
        let article = Article {
            title: "Charts & Things",
            byline: "A. Writer · Example News",
            source_url: "https://example.com/a?b=1&c=2",
            language: "en",
            body: "<p>Intro.</p><figure><img src=\"images/1.png\" alt=\"\"/></figure><p>After.</p>",
            pictures: &pictures,
        };
        write(&article, &path).unwrap();

        let book = crate::reader::Book::load(&path, crate::reader::Typesetting::Styled).unwrap();
        assert_eq!(book.title, "Charts & Things");
        assert_eq!(book.images.len(), 1);
        assert_eq!((book.images[0].width, book.images[0].height), (64, 32));
        let mut epub = epub::doc::EpubDoc::new(&path).unwrap();
        assert!(epub.get_cover().is_some(), "first picture is the cover");
        let _ = std::fs::remove_dir_all(dir);
    }
}
