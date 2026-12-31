//! Reads the stock app's handwritten pages: `<document>/<page>.rm`, format v6.
//!
//! After a text header the file is a list of blocks: a length, a version and a
//! type, then tagged fields. Marginalia needs the pen strokes, the groups that
//! hold them (layers, and ink that moves with typed text) and the typed text;
//! every other block is skipped, so newer kinds of block do no harm.

use anyhow::{bail, ensure, Context};
use std::collections::HashMap;

const HEADER: &[u8] = b"reMarkable .lines file, version=6";
const HEADER_LENGTH: usize = 43;

const TREE_NODE_BLOCK: u8 = 0x02;
const GROUP_ITEM_BLOCK: u8 = 0x04;
const LINE_ITEM_BLOCK: u8 = 0x05;
const ROOT_TEXT_BLOCK: u8 = 0x07;

const ID_FIELD: u64 = 0xF;
const SUBBLOCK_FIELD: u64 = 0xC;
const BYTE8_FIELD: u64 = 0x8;
const BYTE4_FIELD: u64 = 0x4;
const BYTE1_FIELD: u64 = 0x1;

const LINE_ITEM: u8 = 0x03;
const GROUP_ITEM: u8 = 0x02;
/// Points were stored as six floats before this block version, 14 bytes since.
const COMPACT_POINTS_VERSION: u8 = 2;
const FLOAT_POINT_BYTES: usize = 24;
const COMPACT_POINT_BYTES: usize = 14;
/// Compact points store widths in quarter pixels.
const COMPACT_WIDTH_STEPS: f32 = 4.0;

/// Identifies an item within a page: the author and a running number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct StockId(pub u8, pub u64);

/// Ink anchored here belongs to the start of the text rather than to a character.
pub const TEXT_START: StockId = StockId(0, 0xFFFF_FFFF_FFFE);
pub const TEXT_END: StockId = StockId(0, 0xFFFF_FFFF_FFFF);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StockPoint {
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StockLine {
    pub tool: u32,
    pub color: u32,
    pub points: Vec<StockPoint>,
    group: StockId,
}

#[derive(Debug, Clone, Copy, Default)]
struct Group {
    hidden: bool,
    /// The character its ink moves with, and how far right of the origin it sits.
    anchor: Option<(StockId, f32)>,
}

/// One typed character, kept with its id because ink is anchored to characters.
#[derive(Debug, Clone, Copy)]
pub struct TextChar {
    pub id: StockId,
    /// `None` once deleted.
    pub value: Option<char>,
}

#[derive(Debug, Default)]
pub struct StockText {
    pub chars: Vec<TextChar>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

/// A page's ink and typed text. x is 0 at the middle of the page, y at its top.
#[derive(Debug, Default)]
pub struct StockPage {
    lines: Vec<StockLine>,
    groups: HashMap<StockId, Group>,
    parents: HashMap<StockId, StockId>,
    pub text: Option<StockText>,
}

impl StockPage {
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        ensure!(bytes.starts_with(HEADER), "not a version 6 page");
        let mut reader = Reader { bytes: bytes.get(HEADER_LENGTH..).context("the header is cut short")? };
        let mut page = Self::default();
        while !reader.bytes.is_empty() {
            let length = reader.u32()? as usize;
            let [_, _, version, kind] = *reader.array::<4>()?;
            let block = Reader { bytes: reader.take(length)? };
            match kind {
                TREE_NODE_BLOCK => page.read_group(block)?,
                GROUP_ITEM_BLOCK => page.read_group_item(block)?,
                LINE_ITEM_BLOCK => page.read_line(block, version)?,
                ROOT_TEXT_BLOCK => page.text = Some(read_text(block)?),
                _ => {}
            }
        }
        Ok(page)
    }

    fn read_group(&mut self, mut block: Reader) -> anyhow::Result<()> {
        let id = block.id(1)?;
        block.subblock(2)?; // its name
        let mut visible = block.subblock(3)?;
        visible.id(1)?;
        let mut group = Group { hidden: visible.byte(2)? == 0, anchor: None };
        if block.next_is(7, SUBBLOCK_FIELD) {
            let mut anchor = block.subblock(7)?;
            anchor.id(1)?;
            let character = anchor.id(2)?;
            block.subblock(8)?;
            block.subblock(9)?;
            let mut origin = block.subblock(10)?;
            origin.id(1)?;
            group.anchor = Some((character, origin.float(2)?));
        }
        self.groups.insert(id, group);
        Ok(())
    }

    fn read_group_item(&mut self, mut block: Reader) -> anyhow::Result<()> {
        let (parent, value) = read_item(&mut block, GROUP_ITEM)?;
        if let Some(mut value) = value {
            self.parents.insert(value.id(2)?, parent);
        }
        Ok(())
    }

    fn read_line(&mut self, mut block: Reader, version: u8) -> anyhow::Result<()> {
        let (group, value) = read_item(&mut block, LINE_ITEM)?;
        let Some(mut value) = value else { return Ok(()) };
        let tool = value.int(1)?;
        let color = value.int(2)?;
        value.double(3)?; // thickness: already part of each point's width
        value.float(4)?;
        let points = read_points(value.subblock(5)?, version)?;
        self.lines.push(StockLine { tool, color, points, group });
        Ok(())
    }

    /// The visible strokes, each moved to where its group sits on the page.
    /// `character_y` tells how far down the page a character of the text is.
    pub fn placed_lines(&self, character_y: impl Fn(StockId) -> f32) -> Vec<StockLine> {
        self.lines
            .iter()
            .filter_map(|line| {
                let (dx, dy) = self.group_offset(line.group, &character_y)?;
                let mut line = line.clone();
                for point in &mut line.points {
                    point.x += dx;
                    point.y += dy;
                }
                Some(line)
            })
            .collect()
    }

    /// `None` when the group, or one it sits in, is hidden.
    fn group_offset(&self, group: StockId, character_y: &impl Fn(StockId) -> f32) -> Option<(f32, f32)> {
        let (mut dx, mut dy) = (0.0, 0.0);
        let mut current = Some(group);
        // Bounded by the number of groups, in case a damaged file loops.
        for _ in 0..=self.groups.len() {
            let Some(id) = current else { break };
            let details = self.groups.get(&id).copied().unwrap_or_default();
            if details.hidden {
                return None;
            }
            if let Some((character, x)) = details.anchor {
                dx += x;
                dy += character_y(character);
            }
            current = self.parents.get(&id).copied();
        }
        Some((dx, dy))
    }
}

/// The parent group and the value of a scene item; deleted items have no value.
fn read_item<'a>(block: &mut Reader<'a>, expected: u8) -> anyhow::Result<(StockId, Option<Reader<'a>>)> {
    let parent = block.id(1)?;
    for index in 2..=4 {
        block.id(index)?;
    }
    block.int(5)?;
    if !block.next_is(6, SUBBLOCK_FIELD) {
        return Ok((parent, None));
    }
    let mut value = block.subblock(6)?;
    ensure!(value.u8()? == expected, "an item holds another kind of value");
    Ok((parent, Some(value)))
}

fn read_points(points: Reader, version: u8) -> anyhow::Result<Vec<StockPoint>> {
    let float = |bytes: &[u8]| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let size = if version >= COMPACT_POINTS_VERSION { COMPACT_POINT_BYTES } else { FLOAT_POINT_BYTES };
    ensure!(points.bytes.len() % size == 0, "a stroke's points are cut short");
    let point = |bytes: &[u8]| {
        // Compact: x, y, speed (u16), width (u16), direction, pressure. Floats: x, y, speed, direction, width, pressure.
        let width = if size == COMPACT_POINT_BYTES { f32::from(u16::from_le_bytes([bytes[10], bytes[11]])) / COMPACT_WIDTH_STEPS } else { float(&bytes[16..]) };
        StockPoint { x: float(bytes), y: float(&bytes[4..]), width }
    };
    let points: Vec<StockPoint> = points.bytes.chunks_exact(size).map(point).collect();
    ensure!(points.iter().all(|p| p.x.is_finite() && p.y.is_finite() && p.width.is_finite()), "a stroke has impossible coordinates");
    Ok(points)
}

/// A run of characters typed (or deleted) together, after character `left`.
struct TextRun {
    left: StockId,
    chars: Vec<TextChar>,
}

fn read_text(mut block: Reader) -> anyhow::Result<StockText> {
    block.id(1)?;
    let mut content = block.subblock(2)?;
    let mut items = content.subblock(1)?.subblock(1)?;
    let count = items.varuint()?;
    let mut runs = Vec::new();
    for _ in 0..count {
        runs.push(read_text_run(items.subblock(0)?)?);
    }
    let mut position = block.subblock(3)?;
    let x = f64::from_le_bytes(*position.array()?) as f32;
    let y = f64::from_le_bytes(*position.array()?) as f32;
    Ok(StockText { chars: in_reading_order(runs), x, y, width: block.float(4)? })
}

fn read_text_run(mut item: Reader) -> anyhow::Result<TextRun> {
    let StockId(author, first) = item.id(2)?;
    let left = item.id(3)?;
    item.id(4)?;
    let deleted = item.int(5)?;
    let mut values: Vec<Option<char>> = vec![None; deleted as usize];
    if item.next_is(6, SUBBLOCK_FIELD) {
        let mut value = item.subblock(6)?;
        let length = value.varuint()? as usize;
        value.u8()?; // whether it is ASCII
        values = std::str::from_utf8(value.take(length)?)?.chars().map(Some).collect();
    }
    let chars = values.into_iter().zip(first..).map(|(value, number)| TextChar { id: StockId(author, number), value }).collect();
    Ok(TextRun { left, chars })
}

/// Edits are stored in the order they were made, each naming the character it
/// follows; this puts the text back in reading order. Of two runs typed at the
/// same spot, the later one comes first, as when typing there again.
fn in_reading_order(mut runs: Vec<TextRun>) -> Vec<TextChar> {
    runs.sort_by_key(|run| run.chars.first().map(|c| (c.id.1, c.id.0)));
    let mut text: Vec<TextChar> = Vec::new();
    for run in runs {
        let at = text.iter().position(|c| c.id == run.left).map_or(if run.left == StockId::default() { 0 } else { text.len() }, |index| index + 1);
        text.splice(at..at, run.chars);
    }
    text
}

/// Walks a block's tagged fields. Every read is bounds-checked: a damaged file
/// is an error, never a crash.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> anyhow::Result<&'a [u8]> {
        ensure!(length <= self.bytes.len(), "the page file is cut short");
        let (taken, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> anyhow::Result<&'a [u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn u8(&mut self) -> anyhow::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> anyhow::Result<u32> {
        Ok(u32::from_le_bytes(*self.array()?))
    }

    fn varuint(&mut self) -> anyhow::Result<u64> {
        let mut value = 0;
        for shift in (0..u64::BITS).step_by(7) {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bail!("a number is too long")
    }

    fn next_is(&self, index: u64, kind: u64) -> bool {
        Reader { bytes: self.bytes }.varuint().is_ok_and(|tag| tag == index << 4 | kind)
    }

    fn tag(&mut self, index: u64, kind: u64) -> anyhow::Result<()> {
        let tag = self.varuint()?;
        ensure!(tag == index << 4 | kind, "expected field {index} (kind {kind:#x}), found tag {tag:#x}");
        Ok(())
    }

    fn id(&mut self, index: u64) -> anyhow::Result<StockId> {
        self.tag(index, ID_FIELD)?;
        Ok(StockId(self.u8()?, self.varuint()?))
    }

    fn int(&mut self, index: u64) -> anyhow::Result<u32> {
        self.tag(index, BYTE4_FIELD)?;
        self.u32()
    }

    fn float(&mut self, index: u64) -> anyhow::Result<f32> {
        self.tag(index, BYTE4_FIELD)?;
        Ok(f32::from_le_bytes(*self.array()?))
    }

    fn double(&mut self, index: u64) -> anyhow::Result<f64> {
        self.tag(index, BYTE8_FIELD)?;
        Ok(f64::from_le_bytes(*self.array()?))
    }

    fn byte(&mut self, index: u64) -> anyhow::Result<u8> {
        self.tag(index, BYTE1_FIELD)?;
        self.u8()
    }

    fn subblock(&mut self, index: u64) -> anyhow::Result<Reader<'a>> {
        self.tag(index, SUBBLOCK_FIELD)?;
        let length = self.u32()? as usize;
        Ok(Reader { bytes: self.take(length)? })
    }
}

#[cfg(test)]
pub mod sample {
    use super::*;

    fn block(kind: u8, version: u8, body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32).to_le_bytes()[..], &[0, 1, version, kind], body].concat()
    }

    /// A page file with one stroke per list of points, all on one layer.
    pub fn page(strokes: &[&[(f32, f32)]]) -> Vec<u8> {
        let mut file = HEADER.to_vec();
        file.resize(HEADER_LENGTH, b' ');
        for points in strokes {
            let points: Vec<u8> = points.iter().flat_map(|(x, y)| [&x.to_le_bytes()[..], &y.to_le_bytes(), &[0, 0, 16, 0, 0, 128]].concat()).collect();
            const FINELINER: u32 = 17;
            let line = [
                &[LINE_ITEM, 0x14][..], &FINELINER.to_le_bytes(), &[0x24], &0u32.to_le_bytes(), &[0x38], &2f64.to_le_bytes(),
                &[0x44], &0f32.to_le_bytes(), &[0x5C], &(points.len() as u32).to_le_bytes(), &points,
            ].concat();
            let item = [&[0x1F, 0, 11, 0x2F, 1, 1, 0x3F, 0, 0, 0x4F, 0, 0, 0x54][..], &0u32.to_le_bytes(), &[0x6C], &(line.len() as u32).to_le_bytes(), &line].concat();
            file.extend(block(LINE_ITEM_BLOCK, COMPACT_POINTS_VERSION, &item));
        }
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_strokes_with_their_widths() {
        let page = StockPage::parse(&sample::page(&[&[(-10.0, 5.0), (20.5, 6.0)]])).unwrap();
        let lines = page.placed_lines(|_| 0.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].points, [StockPoint { x: -10.0, y: 5.0, width: 4.0 }, StockPoint { x: 20.5, y: 6.0, width: 4.0 }]);
    }

    #[test]
    fn damaged_files_are_errors_not_crashes() {
        let whole = sample::page(&[&[(1.0, 2.0), (3.0, 4.0)]]);
        for length in 0..whole.len() {
            // A cut exactly after the header is an empty page; anywhere else it is an error.
            assert_eq!(StockPage::parse(&whole[..length]).is_ok(), length == HEADER_LENGTH, "cut at {length}");
        }
    }

    #[test]
    fn text_edits_come_back_in_reading_order() {
        let run = |first: u64, left: StockId, text: &str| TextRun {
            left,
            chars: text.chars().zip(first..).map(|(c, n)| TextChar { id: StockId(1, n), value: Some(c) }).collect(),
        };
        let ordered = in_reading_order(vec![run(20, StockId(1, 11), "l"), run(10, StockId::default(), "helo"), run(30, StockId::default(), "> ")]);
        assert_eq!(ordered.iter().filter_map(|c| c.value).collect::<String>(), "> hello");
    }
}
