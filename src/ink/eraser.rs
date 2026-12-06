//! Precise eraser: removes only the ink under the eraser, splitting strokes in two
//! where it passes through the middle.

use super::stroke::{Stroke, StrokePoint};
use crate::geometry::Point;

/// Erases every stroke point within `radius` of `at`. Returns true if anything changed.
pub fn erase_at(strokes: &mut Vec<Stroke>, at: Point, radius: f32) -> bool {
    let mut changed = false;
    let mut result = Vec::with_capacity(strokes.len());
    for stroke in strokes.drain(..) {
        if !stroke.bounds().inflate(radius).contains(at) {
            result.push(stroke);
            continue;
        }
        let pieces = split_around(&stroke, at, radius);
        if pieces.len() != 1 || pieces[0].points.len() != stroke.points.len() {
            changed = true;
        }
        result.extend(pieces);
    }
    *strokes = result;
    changed
}

fn split_around(stroke: &Stroke, at: Point, radius: f32) -> Vec<Stroke> {
    let mut pieces = Vec::new();
    let mut current: Vec<StrokePoint> = Vec::new();
    for point in &stroke.points {
        if point.pos().distance_to(at) <= radius {
            flush_piece(stroke, &mut current, &mut pieces);
        } else {
            current.push(*point);
        }
    }
    flush_piece(stroke, &mut current, &mut pieces);
    pieces
}

fn flush_piece(template: &Stroke, points: &mut Vec<StrokePoint>, pieces: &mut Vec<Stroke>) {
    if !points.is_empty() {
        pieces.push(Stroke { points: std::mem::take(points), ..template.clone() });
    }
}

/// Stroke eraser: removes whole strokes touched by the eraser.
pub fn erase_strokes_at(strokes: &mut Vec<Stroke>, at: Point, radius: f32) -> bool {
    let before = strokes.len();
    strokes.retain(|stroke| !stroke.points.iter().any(|p| p.pos().distance_to(at) <= radius + stroke.width / 2.0));
    strokes.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::InkTool;

    fn horizontal_line(points: usize) -> Stroke {
        let pts: Vec<Point> = (0..points).map(|i| Point::new(i as f32 * 10.0, 0.0)).collect();
        Stroke::from_points(InkTool::Fineliner, 2.0, &pts, Default::default())
    }

    #[test]
    fn erasing_the_middle_splits_a_stroke() {
        let mut strokes = vec![horizontal_line(11)];
        assert!(erase_at(&mut strokes, Point::new(50.0, 0.0), 5.0));
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[0].points.len(), 5);
        assert_eq!(strokes[1].points.len(), 5);
    }

    #[test]
    fn erasing_empty_space_changes_nothing() {
        let mut strokes = vec![horizontal_line(5)];
        assert!(!erase_at(&mut strokes, Point::new(500.0, 500.0), 5.0));
        assert_eq!(strokes.len(), 1);
    }

    #[test]
    fn stroke_eraser_removes_whole_stroke() {
        let mut strokes = vec![horizontal_line(5), horizontal_line(2)];
        strokes[1].translate(0.0, 300.0);
        assert!(erase_strokes_at(&mut strokes, Point::new(20.0, 0.0), 4.0));
        assert_eq!(strokes.len(), 1);
    }
}
