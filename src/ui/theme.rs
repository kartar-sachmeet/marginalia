//! Visual constants, modelled on the stock launcher: white canvas, black type,
//! thin gray rules, generous touch targets.

pub const UI_FONT_PX: f32 = 30.0;
pub const SMALL_FONT_PX: f32 = 24.0;
pub const TITLE_FONT_PX: f32 = 44.0;
pub const ANSWER_FONT_PX: f32 = 28.0;

pub const RULE_WIDTH: f32 = 2.0;
pub const CORNER_RADIUS: f32 = 14.0;

/// Left tool column in notebooks.
pub const TOOLBAR_WIDTH: f32 = 104.0;
pub const TOOL_BUTTON_SIZE: f32 = 80.0;

pub const TOPBAR_HEIGHT: f32 = 120.0;
pub const SIDEBAR_WIDTH: f32 = 340.0;
pub const SIDEBAR_ITEM_HEIGHT: f32 = 84.0;

/// Height of the toggleable AI drawer at the bottom of the screen.
pub const AI_PANEL_HEIGHT: f32 = 640.0;

/// The pen-tap "next page" zone in the bottom-right corner.
pub const PAGE_CORNER_SIZE: f32 = 150.0;

/// Held this long without moving, a press opens a context menu.
pub const LONG_PRESS_MS: u128 = 600;
/// Pen movement beyond this still counts as a tap rather than a drag.
pub const TAP_SLOP_PX: f32 = 14.0;

/// How close the eraser end must come to ink to erase it.
pub const ERASER_RADIUS: f32 = 18.0;
/// Pen samples closer than this to the previous one are skipped.
pub const MIN_POINT_DISTANCE: f32 = 1.0;
