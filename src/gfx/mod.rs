//! Software rendering: a grayscale-friendly canvas, text and icons.

pub mod canvas;
pub mod icons;
pub mod image;
pub mod text;

pub use canvas::{Canvas, Gray, Turn};
pub use text::{Face, Fonts, TextRenderer};
