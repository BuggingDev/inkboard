// SPDX-License-Identifier: GPL-3.0-or-later
//! Stamps and signatures: a personal library of reusable markups.
//!
//! Any selection (a handwritten signature, a "checked" mark, a symbol, a
//! boxed comment) can be saved as a stamp and placed again on any page or
//! board with one click. Stamps are plain InkBoard annotations, so they stay
//! vector, keep pressure, and save as standard PDF annotations. The library
//! lives in `stamps.json` next to the settings.

use std::path::PathBuf;

use egui::{Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::model::{new_id, Annotation};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stamp {
    pub name: String,
    /// Annotations with their bounding box's top-left corner at the origin.
    pub annotations: Vec<Annotation>,
}

impl Stamp {
    pub fn size(&self) -> Vec2 {
        bounds(&self.annotations).size()
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct StampLibrary {
    pub stamps: Vec<Stamp>,
}

fn bounds(anns: &[Annotation]) -> Rect {
    anns.iter().fold(Rect::NOTHING, |r, a| r.union(a.bbox()))
}

impl StampLibrary {
    pub fn path() -> Option<PathBuf> {
        if cfg!(test) {
            return Some(std::env::temp_dir().join(format!("inkboard-tests-stamps-{}.json", std::process::id())));
        }
        crate::settings::Settings::config_dir().map(|d| d.join("stamps.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no config directory")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    /// Add `anns` as a new stamp; returns its index.
    pub fn add(&mut self, name: String, anns: &[Annotation]) -> usize {
        let origin = bounds(anns).min;
        let annotations = anns
            .iter()
            .map(|a| {
                let mut a = a.clone();
                a.translate(Pos2::ZERO - origin);
                a.source = None;
                a.nm = None;
                a
            })
            .collect();
        self.stamps.push(Stamp { name, annotations });
        self.stamps.len() - 1
    }

    /// Fresh copies of stamp `i`, centred on `center` (page points).
    pub fn instantiate(&self, i: usize, center: Pos2) -> Vec<Annotation> {
        let Some(stamp) = self.stamps.get(i) else { return Vec::new() };
        let offset = center - stamp.size() * 0.5;
        stamp
            .annotations
            .iter()
            .map(|a| {
                let mut a = a.clone();
                a.id = new_id();
                a.translate(offset.to_vec2());
                a
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{actions, Action, AppState, Tool};
    use crate::model::{Annotation, InkPoint, Kind, PaperTemplate};
    use crate::settings::Settings;
    use egui::{Color32, Pos2};

    #[test]
    fn selection_becomes_a_reusable_stamp() {
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        state.stamps.stamps.clear();
        actions::apply(&mut state, &ctx, Action::NewNotebook { template: PaperTemplate::Blank, size: Default::default(), landscape: false });
        let sig: Vec<InkPoint> = (0..20).map(|i| InkPoint::new(Pos2::new(100.0 + i as f32 * 3.0, 200.0 + (i as f32).sin() * 8.0), 0.6)).collect();
        let ann = Annotation::new(Kind::Ink { points: sig, highlighter: false }, Color32::BLACK, 1.5, 1.0);
        let id = ann.id;
        state.doc.as_mut().unwrap().pages[0].annotations.push(ann);
        state.selection.set(0, vec![id]);
        actions::apply(&mut state, &ctx, Action::SaveSelectionAsStamp);
        assert_eq!(state.stamps.stamps.len(), 1);
        // Saved to disk and loaded back.
        let loaded = super::StampLibrary::load();
        assert_eq!(loaded.stamps.len(), 1);
        assert_eq!(loaded.stamps[0].annotations.len(), 1);
        let b = loaded.stamps[0].annotations[0].bbox();
        assert!(b.min.x.abs() < 2.0 && b.min.y.abs() < 2.0, "{b:?}");

        actions::apply(&mut state, &ctx, Action::InsertStamp(0));
        let doc = state.doc.as_ref().unwrap();
        let page = state.selection.page;
        assert_eq!(doc.pages.iter().map(|p| p.annotations.len()).sum::<usize>(), 2);
        assert_eq!(state.tools.tool, Tool::Select);
        assert_eq!(state.selection.ids.len(), 1);
        assert_ne!(state.selection.ids[0], id);
        let placed = doc.pages[page].annot(state.selection.ids[0]).expect("placed");
        assert!(matches!(placed.kind, Kind::Ink { .. }));

        // Pictures go in the same way: centred, selected, Select tool.
        let png = std::env::temp_dir().join(format!("inkboard-tests-pic-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(3000, 1500, image::Rgba([10, 200, 30, 255])).save(&png).unwrap();
        actions::apply(&mut state, &ctx, Action::InsertImage(png.clone()));
        let _ = std::fs::remove_file(&png);
        let doc = state.doc.as_ref().unwrap();
        let pic = doc.pages[state.selection.page].annot(state.selection.ids[0]).expect("picture");
        match &pic.kind {
            Kind::Image { rect, image } => {
                // Scaled down to 2048 px on the long side, aspect kept.
                assert_eq!(image.size, [2048, 1024]);
                assert!((rect.width() / rect.height() - 2.0).abs() < 0.01, "{rect:?}");
            }
            other => panic!("picture expected: {other:?}"),
        }

        actions::apply(&mut state, &ctx, Action::DeleteStamp(0));
        assert!(state.stamps.stamps.is_empty());
        let _ = std::fs::remove_file(super::StampLibrary::path().unwrap());
    }
}
