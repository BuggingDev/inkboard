// SPDX-License-Identifier: GPL-3.0-or-later
//! Document model: page geometry, annotations, pages, documents and history.

pub mod annot;
pub mod document;
pub mod geom;
pub mod history;

pub use annot::*;
pub use document::*;
pub use geom::*;
pub use history::*;
