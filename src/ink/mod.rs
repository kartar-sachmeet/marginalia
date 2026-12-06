//! Pen ink: strokes, how each tool renders, erasing, lasso selection and undo.

pub mod eraser;
pub mod history;
pub mod lasso;
pub mod stroke;

pub use stroke::{Author, InkTool, Stroke, StrokePoint};
