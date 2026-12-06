//! What the computer reports back while it forwards the pen.
//!
//! `tools/marginalia-tablet watch` rewrites a one-line file on the tablet every
//! second while remouse runs: `<orientation> <scaling> <width> <height>`, using
//! remouse's own option names and the computer screen's size in pixels. The
//! tablet uses it to show that the computer is connected and which part of the
//! panel maps onto that screen. A file that stops being refreshed means the
//! computer went away.

use crate::geometry::Rect;
use crate::gfx::Turn;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Name of the file the host script keeps fresh while it forwards the pen.
pub const LINK_FILE_NAME: &str = "tablet-link";
/// The host rewrites the file every second; allow a few missed beats.
const LINK_FRESHNESS: Duration = Duration::from_secs(3);

/// Which edge the tablet's bottom (the USB port) points to, as remouse's
/// `--orientation` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Right,
    Left,
    Top,
    Bottom,
}

/// Matches the host script's default, so the screen doesn't turn when it connects.
pub const DEFAULT_ORIENTATION: Orientation = Orientation::Right;

impl Orientation {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "right" => Orientation::Right,
            "left" => Orientation::Left,
            "top" => Orientation::Top,
            "bottom" => Orientation::Bottom,
            _ => return None,
        })
    }

    pub fn turn(self) -> Turn {
        match self {
            Orientation::Right => Turn::CounterClockwise,
            Orientation::Left => Turn::Clockwise,
            Orientation::Top => Turn::UpsideDown,
            Orientation::Bottom => Turn::Upright,
        }
    }
}

/// remouse's `--mode`: how the tablet's shape meets the screen's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scaling {
    /// The whole screen is reachable; the tablet's extra length goes unused.
    Fill,
    /// The whole tablet is used; part of the screen may be out of reach.
    Fit,
    /// Both whole, with the aspect ratio distorted.
    Stretch,
}

impl Scaling {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "fill" => Scaling::Fill,
            "fit" => Scaling::Fit,
            "stretch" => Scaling::Stretch,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HostLink {
    pub orientation: Orientation,
    pub scaling: Scaling,
    pub screen_width: f32,
    pub screen_height: f32,
}

impl HostLink {
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        let orientation = Orientation::parse(words.next()?)?;
        let scaling = Scaling::parse(words.next()?)?;
        let screen_width: f32 = words.next()?.parse().ok()?;
        let screen_height: f32 = words.next()?.parse().ok()?;
        (screen_width > 0.0 && screen_height > 0.0).then_some(Self { orientation, scaling, screen_width, screen_height })
    }

    /// Reads the link file, ignoring it once the host stopped refreshing it.
    pub fn read_fresh(path: &Path) -> Option<Self> {
        let modified = std::fs::metadata(path).and_then(|meta| meta.modified()).ok()?;
        let age = SystemTime::now().duration_since(modified).unwrap_or_default();
        if age > LINK_FRESHNESS {
            return None;
        }
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }

    /// The part of an upright view (`view_width` x `view_height`) that reaches
    /// the computer screen, mirroring remouse's remap: the tablet is scaled
    /// uniformly (except `Stretch`) and centred, and whatever falls outside the
    /// screen is dead.
    pub fn mapped_area(&self, view_width: f32, view_height: f32) -> Rect {
        let width_ratio = self.screen_width / view_width;
        let height_ratio = self.screen_height / view_height;
        let screen_pixels_per_view_pixel = match self.scaling {
            Scaling::Fill => width_ratio.max(height_ratio),
            Scaling::Fit => width_ratio.min(height_ratio),
            Scaling::Stretch => return Rect::new(0.0, 0.0, view_width, view_height),
        };
        let width = (self.screen_width / screen_pixels_per_view_pixel).min(view_width);
        let height = (self.screen_height / screen_pixels_per_view_pixel).min(view_height);
        Rect::new((view_width - width) / 2.0, (view_height - height) / 2.0, width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANDSCAPE_VIEW: (f32, f32) = (1872.0, 1404.0);

    #[test]
    fn parses_the_host_line_and_rejects_nonsense() {
        let link = HostLink::parse("right fill 3072 1920\n").unwrap();
        assert_eq!(link.orientation, Orientation::Right);
        assert_eq!(link.scaling, Scaling::Fill);
        assert_eq!((link.screen_width, link.screen_height), (3072.0, 1920.0));
        assert!(HostLink::parse("sideways fill 3072 1920").is_none());
        assert!(HostLink::parse("right fill 0 1920").is_none());
        assert!(HostLink::parse("right fill").is_none());
    }

    #[test]
    fn fill_crops_the_tablet_to_a_wide_screen() {
        let link = HostLink::parse("right fill 3072 1920").unwrap();
        let area = link.mapped_area(LANDSCAPE_VIEW.0, LANDSCAPE_VIEW.1);
        assert_eq!(area.w, LANDSCAPE_VIEW.0);
        assert!((area.h - 1170.0).abs() < 1.0, "16:10 screen uses 1170 of 1404 rows, got {}", area.h);
        assert!((area.y - (LANDSCAPE_VIEW.1 - area.h) / 2.0).abs() < 0.01);
    }

    #[test]
    fn fit_and_stretch_use_the_whole_tablet() {
        for scaling in ["fit", "stretch"] {
            let link = HostLink::parse(&format!("right {scaling} 3072 1920")).unwrap();
            let area = link.mapped_area(LANDSCAPE_VIEW.0, LANDSCAPE_VIEW.1);
            assert_eq!((area.x, area.y, area.w, area.h), (0.0, 0.0, LANDSCAPE_VIEW.0, LANDSCAPE_VIEW.1));
        }
    }
}
