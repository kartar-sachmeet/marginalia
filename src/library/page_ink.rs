//! Imported pages' ink, one compact file per page (`documents/<id>.ink/<n>.ink`).
//!
//! A long-kept notebook can hold millions of points: far too many to read, and
//! save again after every edit, as one JSON file. Its pages are read one at a
//! time instead, and only pages written on since move into the notebook's JSON.

use crate::ink::{Author, InkTool, Stroke, StrokePoint};
use anyhow::{ensure, Context};
use std::path::Path;

const MAGIC: &[u8; 8] = b"MRGINK01";
const POINT_BYTES: usize = 12;

pub fn write(path: &Path, strokes: &[Stroke]) -> anyhow::Result<()> {
    let points: usize = strokes.iter().map(|s| s.points.len()).sum();
    let mut bytes = Vec::with_capacity(MAGIC.len() + strokes.len() * 9 + points * POINT_BYTES);
    bytes.extend(MAGIC);
    for stroke in strokes {
        let tool = InkTool::ALL.iter().position(|t| *t == stroke.tool).context("unknown pen")?;
        bytes.push(tool as u8);
        bytes.extend(stroke.width.to_le_bytes());
        bytes.extend((stroke.points.len() as u32).to_le_bytes());
        for value in stroke.points.iter().flat_map(|p| [p.x, p.y, p.pressure]) {
            bytes.extend(value.to_le_bytes());
        }
    }
    std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}

pub fn read(path: &Path) -> anyhow::Result<Vec<Stroke>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut rest = bytes.strip_prefix(MAGIC).context("not an ink file")?;
    let mut strokes = Vec::new();
    while !rest.is_empty() {
        let tool = *InkTool::ALL.get(usize::from(take(&mut rest, 1)?[0])).context("unknown pen")?;
        let width = float(take(&mut rest, 4)?);
        let count = u32::from_le_bytes(take(&mut rest, 4)?.try_into()?) as usize;
        let points = take(&mut rest, count.checked_mul(POINT_BYTES).context("impossible stroke length")?)?
            .chunks_exact(POINT_BYTES)
            .map(|p| StrokePoint { x: float(p), y: float(&p[4..]), pressure: float(&p[8..]) })
            .collect();
        strokes.push(Stroke { tool, width, points, author: Author::User });
    }
    Ok(strokes)
}

fn take<'a>(rest: &mut &'a [u8], length: usize) -> anyhow::Result<&'a [u8]> {
    ensure!(length <= rest.len(), "the ink file is cut short");
    let (taken, after) = rest.split_at(length);
    *rest = after;
    Ok(taken)
}

fn float(bytes: &[u8]) -> f32 {
    f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_survives_a_round_trip() {
        let path = std::env::temp_dir().join(format!("marginalia-ink-test-{}.ink", std::process::id()));
        let points = vec![StrokePoint { x: 1.5, y: -2.25, pressure: 0.7 }, StrokePoint { x: 1403.9, y: 1871.0, pressure: 0.1 }];
        let strokes = vec![Stroke { tool: InkTool::Highlighter, width: 28.0, points, author: Author::User }, Stroke::new(InkTool::Fineliner, 3.5)];
        write(&path, &strokes).unwrap();
        assert_eq!(read(&path).unwrap(), strokes);
        std::fs::remove_file(path).unwrap();
    }
}
