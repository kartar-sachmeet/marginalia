//! Lasso selection: draw a loop around ink to select it, then move, duplicate,
//! delete or hand it to the AI.

use super::stroke::Stroke;
use crate::geometry::{Point, Rect};

/// Fraction of a stroke's points that must fall inside the loop for it to be selected.
/// A majority rule forgives a lasso that clips the tail of a letter.
const SELECTION_MAJORITY: f32 = 0.5;

pub fn point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    let mut inside = false;
    let mut j = polygon.len().wrapping_sub(1);
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        let crosses = (a.y > point.y) != (b.y > point.y);
        if crosses && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Indices of strokes enclosed by the lasso loop.
pub fn select(strokes: &[Stroke], polygon: &[Point]) -> Vec<usize> {
    const MIN_POLYGON_POINTS: usize = 3;
    if polygon.len() < MIN_POLYGON_POINTS {
        return Vec::new();
    }
    let Some(loop_bounds) = Rect::bounding(polygon.iter().copied()) else { return Vec::new() };
    strokes
        .iter()
        .enumerate()
        .filter(|(_, stroke)| stroke.bounds().intersects(&loop_bounds))
        .filter(|(_, stroke)| {
            let inside = stroke.points.iter().filter(|p| point_in_polygon(p.pos(), polygon)).count();
            inside as f32 / stroke.points.len().max(1) as f32 > SELECTION_MAJORITY
        })
        .map(|(index, _)| index)
        .collect()
}

/// An active selection on a page.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub indices: Vec<usize>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn bounds(&self, strokes: &[Stroke]) -> Option<Rect> {
        self.indices
            .iter()
            .filter_map(|&i| strokes.get(i))
            .map(Stroke::bounds)
            .reduce(|a, b| a.union(&b))
    }

    pub fn translate(&self, strokes: &mut [Stroke], dx: f32, dy: f32) {
        for &i in &self.indices {
            if let Some(stroke) = strokes.get_mut(i) {
                stroke.translate(dx, dy);
            }
        }
    }

    pub fn delete(&mut self, strokes: &mut Vec<Stroke>) {
        let mut sorted = std::mem::take(&mut self.indices);
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for i in sorted {
            if i < strokes.len() {
                strokes.remove(i);
            }
        }
    }

    /// Copies the selected strokes, offset so the copy is visible; the copy becomes the selection.
    pub fn duplicate(&mut self, strokes: &mut Vec<Stroke>, offset: f32) {
        let copies: Vec<Stroke> = self
            .indices
            .iter()
            .filter_map(|&i| strokes.get(i).cloned())
            .map(|mut s| {
                s.translate(offset, offset);
                s
            })
            .collect();
        let start = strokes.len();
        strokes.extend(copies);
        self.indices = (start..strokes.len()).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::InkTool;

    fn square(x: f32, y: f32, size: f32) -> Vec<Point> {
        vec![Point::new(x, y), Point::new(x + size, y), Point::new(x + size, y + size), Point::new(x, y + size)]
    }

    fn short_stroke(x: f32, y: f32) -> Stroke {
        Stroke::from_points(InkTool::Ballpoint, 2.0, &[Point::new(x, y), Point::new(x + 5.0, y + 5.0)], Default::default())
    }

    #[test]
    fn selects_only_enclosed_strokes() {
        let strokes = vec![short_stroke(10.0, 10.0), short_stroke(500.0, 500.0)];
        assert_eq!(select(&strokes, &square(0.0, 0.0, 100.0)), vec![0]);
    }

    #[test]
    fn delete_and_duplicate_keep_indices_consistent() {
        let mut strokes = vec![short_stroke(10.0, 10.0), short_stroke(20.0, 20.0), short_stroke(900.0, 900.0)];
        let mut selection = Selection { indices: select(&strokes, &square(0.0, 0.0, 100.0)) };
        selection.duplicate(&mut strokes, 10.0);
        assert_eq!(strokes.len(), 5);
        assert_eq!(selection.indices, vec![3, 4]);
        selection.delete(&mut strokes);
        assert_eq!(strokes.len(), 3);
    }
}
