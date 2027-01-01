//! The small part of CSS that decides how a book's text looks: alignment,
//! italics, weight, size, capitals, margins and indents. Everything else, and
//! anything malformed, is skipped.

use std::collections::HashMap;

/// An em where the book gives a size in pixels or points.
const PX_PER_EM: f32 = 16.0;
const PT_PER_EM: f32 = 12.0;
/// A percentage margin is of the text's width: about this many ems.
const EMS_PER_LINE: f32 = 30.0;
/// `font-weight` numbers from here on are shown bold.
const BOLD_WEIGHT: u32 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Caps {
    #[default]
    Normal,
    Small,
    All,
}

/// Text raised or lowered, and smaller: footnote marks, exponents, indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shift {
    #[default]
    None,
    Super,
    Sub,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measure {
    /// Times the element's (or, for a font size, its parent's) size.
    Times(f32),
    /// In ems of the book's normal text.
    Fixed(f32),
}

impl Measure {
    pub fn of(self, size: f32) -> f32 {
        match self {
            Measure::Times(factor) => factor * size,
            Measure::Fixed(ems) => ems,
        }
    }
}

/// What the rules for an element say; `None` where they say nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Declared {
    pub align: Option<TextAlign>,
    pub italic: Option<bool>,
    pub bold: Option<bool>,
    pub size: Option<Measure>,
    pub caps: Option<Caps>,
    pub shift: Option<Shift>,
    pub indent: Option<Measure>,
    pub above: Option<Measure>,
    pub below: Option<Measure>,
    pub margin_left: Option<Measure>,
    pub margin_right: Option<Measure>,
    pub padding_left: Option<Measure>,
    pub padding_right: Option<Measure>,
    pub unmarked_list: Option<bool>,
}

impl Declared {
    /// Reads `property: value; …`, over what is already declared.
    pub fn read(&mut self, declarations: &str) {
        for declaration in declarations.split(';') {
            let Some((property, value)) = declaration.split_once(':') else { continue };
            let value = value.to_ascii_lowercase();
            let value = value.split('!').next().unwrap_or_default().trim();
            self.declare(property.trim().to_ascii_lowercase().as_str(), value);
        }
    }

    fn declare(&mut self, property: &str, value: &str) {
        match property {
            "text-align" => {
                self.align = match value {
                    "center" => Some(TextAlign::Center),
                    "right" | "end" => Some(TextAlign::Right),
                    "left" | "start" => Some(TextAlign::Left),
                    "justify" => Some(TextAlign::Justify),
                    _ => self.align,
                }
            }
            "font-style" => self.italic = Some(matches!(value, "italic" | "oblique")),
            "font-weight" => self.bold = Some(value.starts_with("bold") || value.parse().is_ok_and(|weight: u32| weight >= BOLD_WEIGHT)),
            "font-size" => self.size = font_size(value).or(self.size),
            "font-variant" | "font-variant-caps" => self.caps = Some(if value.contains("small-caps") { Caps::Small } else { Caps::Normal }),
            "text-transform" => self.caps = Some(if value == "uppercase" { Caps::All } else { Caps::Normal }),
            "vertical-align" => {
                self.shift = match value {
                    "super" | "text-top" | "top" => Some(Shift::Super),
                    "sub" | "text-bottom" => Some(Shift::Sub),
                    "baseline" => Some(Shift::None),
                    _ => self.shift,
                }
            }
            "text-indent" => self.indent = length(value).or(self.indent),
            "margin-top" => self.above = length(value).or(self.above),
            "margin-bottom" => self.below = length(value).or(self.below),
            "margin-left" => self.margin_left = length(value).or(self.margin_left),
            "margin-right" => self.margin_right = length(value).or(self.margin_right),
            "padding-left" => self.padding_left = length(value).or(self.padding_left),
            "padding-right" => self.padding_right = length(value).or(self.padding_right),
            "margin" => {
                let [top, right, bottom, left] = four_sides(value);
                (self.above, self.below) = (top.or(self.above), bottom.or(self.below));
                (self.margin_left, self.margin_right) = (left.or(self.margin_left), right.or(self.margin_right));
            }
            "padding" => {
                let [_, right, _, left] = four_sides(value);
                (self.padding_left, self.padding_right) = (left.or(self.padding_left), right.or(self.padding_right));
            }
            "list-style" | "list-style-type" => self.unmarked_list = Some(value.contains("none")),
            _ => {}
        }
    }
}

/// Top, right, bottom and left from a shorthand of one to four lengths.
fn four_sides(value: &str) -> [Option<Measure>; 4] {
    let sides: Vec<Option<Measure>> = value.split_whitespace().map(length).collect();
    match sides[..] {
        [all] => [all; 4],
        [vertical, horizontal] => [vertical, horizontal, vertical, horizontal],
        [top, horizontal, bottom] => [top, horizontal, bottom, horizontal],
        [top, right, bottom, left] => [top, right, bottom, left],
        _ => [None; 4],
    }
}

fn length(value: &str) -> Option<Measure> {
    let unit_at = value.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(value.len());
    let (number, unit) = value.split_at(unit_at);
    let number: f32 = number.trim().parse().ok().filter(|n: &f32| n.is_finite())?;
    match unit {
        "em" => Some(Measure::Times(number)),
        "ex" | "ch" => Some(Measure::Times(number / 2.0)),
        "rem" => Some(Measure::Fixed(number)),
        "px" => Some(Measure::Fixed(number / PX_PER_EM)),
        "pt" => Some(Measure::Fixed(number / PT_PER_EM)),
        "%" => Some(Measure::Fixed(number / 100.0 * EMS_PER_LINE)),
        "" if number == 0.0 => Some(Measure::Fixed(0.0)),
        _ => None,
    }
}

fn font_size(value: &str) -> Option<Measure> {
    if let Some(percent) = value.strip_suffix('%') {
        return percent.trim().parse().ok().map(|percent: f32| Measure::Times(percent / 100.0));
    }
    let keyword = match value {
        "smaller" => Some(Measure::Times(0.83)),
        "larger" => Some(Measure::Times(1.2)),
        "xx-small" => Some(Measure::Fixed(0.6)),
        "x-small" => Some(Measure::Fixed(0.75)),
        "small" => Some(Measure::Fixed(0.89)),
        "medium" => Some(Measure::Fixed(1.0)),
        "large" => Some(Measure::Fixed(1.2)),
        "x-large" => Some(Measure::Fixed(1.5)),
        "xx-large" => Some(Measure::Fixed(2.0)),
        _ => None,
    };
    keyword.or_else(|| length(value)).filter(|size| size.of(1.0) > 0.0)
}

/// The tag name and classes of an element.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    pub tag: String,
    pub classes: Vec<String>,
}

/// `p.quote.first`: a tag, classes, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
}

impl Compound {
    /// `None` for what isn't understood (ids, attributes, `:first-letter`).
    fn parse(text: &str) -> Option<Self> {
        if text.contains(['#', '[', ':', '+', '~']) {
            return None;
        }
        let mut parts = text.split('.');
        let tag = parts.next().filter(|tag| !tag.is_empty() && *tag != "*").map(str::to_ascii_lowercase);
        Some(Self { tag, classes: parts.map(str::to_owned).collect() })
    }

    fn matches(&self, names: &Names) -> bool {
        self.tag.as_ref().is_none_or(|tag| *tag == names.tag) && self.classes.iter().all(|class| names.classes.contains(class))
    }
}

#[derive(Debug, Clone)]
struct Rule {
    /// Outermost first; the last one names the element itself.
    path: Vec<Compound>,
    /// (classes, tags): more specific rules win.
    specificity: (usize, usize),
    declared: String,
}

/// A chapter's rules, in the order they were given.
#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    rules: Vec<Rule>,
    /// Rules by the last compound's first class, or its tag ("" if it has neither).
    index: HashMap<String, Vec<usize>>,
}

impl Stylesheet {
    pub fn add(&mut self, css: &str) {
        let css = without_comments(css);
        let mut rest = css.as_str();
        while let Some(open) = rest.find('{') {
            let selectors = rest[..open].rsplit([';', '}']).next().unwrap_or_default().trim();
            let Some(body_length) = block_length(&rest[open + 1..]) else { return };
            let body = &rest[open + 1..open + 1 + body_length];
            rest = &rest[(open + body_length + 2).min(rest.len())..];
            // @font-face, @media and the like: not for this page.
            if !selectors.starts_with('@') {
                selectors.split(',').for_each(|selector| self.add_rule(selector, body));
            }
        }
    }

    fn add_rule(&mut self, selector: &str, declared: &str) {
        let parts = selector.split(|c: char| c.is_whitespace() || c == '>').filter(|part| !part.is_empty());
        let Some(path) = parts.map(Compound::parse).collect::<Option<Vec<_>>>() else { return };
        let Some(last) = path.last() else { return };
        let key = last.classes.first().or(last.tag.as_ref()).cloned().unwrap_or_default();
        let specificity = (path.iter().map(|part| part.classes.len()).sum(), path.iter().filter(|part| part.tag.is_some()).count());
        self.index.entry(key).or_default().push(self.rules.len());
        self.rules.push(Rule { path, specificity, declared: declared.to_owned() });
    }

    /// What the rules say about `element` inside `ancestors` (outermost first).
    pub fn declared<'a>(&self, element: &Names, ancestors: impl DoubleEndedIterator<Item = &'a Names> + Clone) -> Declared {
        let keys = element.classes.iter().map(String::as_str).chain([element.tag.as_str(), ""]);
        let mut matching: Vec<usize> = keys
            .filter_map(|key| self.index.get(key))
            .flatten()
            .copied()
            .filter(|&index| applies(&self.rules[index].path, element, ancestors.clone()))
            .collect();
        matching.sort_by_key(|&index| (self.rules[index].specificity, index));
        let mut declared = Declared::default();
        matching.into_iter().for_each(|index| declared.read(&self.rules[index].declared));
        declared
    }
}

fn applies<'a>(path: &[Compound], element: &Names, ancestors: impl DoubleEndedIterator<Item = &'a Names>) -> bool {
    let Some((last, outer)) = path.split_last() else { return false };
    if !last.matches(element) {
        return false;
    }
    let mut ancestors = ancestors.rev();
    outer.iter().rev().all(|part| ancestors.any(|names| part.matches(names)))
}

/// The length of a `{…}` body up to its closing brace, past any nested ones.
fn block_length(body: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start + 2..].find("*/").map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(tag: &str, classes: &[&str]) -> Names {
        Names { tag: tag.into(), classes: classes.iter().map(|class| class.to_string()).collect() }
    }

    #[test]
    fn the_most_specific_matching_rule_wins() {
        let mut sheet = Stylesheet::default();
        sheet.add("@font-face { src: url(a) } /* p { } */ .quote { text-align: right; margin: 1em 2em } p { text-align: center; font-style: italic }
                   @media print { p { font-weight: bold } } div.epigraph p { font-size: 90% } #id p { font-weight: bold }");
        let quote = sheet.declared(&names("p", &["quote"]), [].iter());
        assert_eq!(quote.align, Some(TextAlign::Right), "a class beats a tag, whatever the order");
        assert_eq!(quote.italic, Some(true));
        assert_eq!((quote.above, quote.margin_left), (Some(Measure::Times(1.0)), Some(Measure::Times(2.0))));
        assert_eq!((quote.bold, quote.size), (None, None));
        let inside = sheet.declared(&names("p", &[]), [names("body", &[]), names("div", &["epigraph"]), names("div", &[])].iter());
        assert_eq!(inside.size, Some(Measure::Times(0.9)));
    }

    #[test]
    fn lengths_are_in_ems_and_nonsense_is_skipped() {
        assert_eq!(length("24px"), Some(Measure::Fixed(1.5)));
        assert_eq!(length("-1.5em"), Some(Measure::Times(-1.5)));
        assert_eq!(length("auto"), None);
        let mut declared = Declared::default();
        declared.read("font-size: 0; text-indent: inherit; margin-left: 10%; font-weight: 700 !important; }{");
        assert_eq!((declared.size, declared.indent, declared.bold), (None, None, Some(true)));
        assert_eq!(declared.margin_left, Some(Measure::Fixed(3.0)));
        Stylesheet::default().add("p { color: red");
    }
}
