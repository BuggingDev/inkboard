// SPDX-License-Identifier: GPL-3.0-or-later
//! Document tabs (like Firefox's).
//!
//! The active tab lives in the usual `AppState` fields (`doc`, `history`,
//! `selection`, `view`, `sidebar`), so the rest of the app does not know
//! about tabs. The other tabs are parked here; switching swaps them. A tab
//! may hold no document: it shows the start screen ("+" opens one).
//!
//! * Opening or creating a document while one is open puts it in a new tab
//!   right of the current one; opening a file that is already open switches
//!   to its tab.
//! * Closing the last tab leaves one empty tab (the start screen).
//! * Render caches are per document and are dropped on every switch.

use crate::app::state::Selection;
use crate::model::History;
use crate::app::AppState;
use crate::canvas::view::Viewport;
use crate::model::Document;
use crate::ui::sidebar::SidebarState;

/// A tab that is not shown.
pub struct ParkedTab {
    pub doc: Option<Document>,
    history: History,
    selection: Selection,
    view: Viewport,
    sidebar: SidebarState,
}

pub struct Tabs {
    /// One entry per tab, in order; `None` at `active` (that tab is live in
    /// `AppState`).
    slots: Vec<Option<ParkedTab>>,
    active: usize,
}

impl Default for Tabs {
    fn default() -> Self {
        Self { slots: vec![None], active: 0 }
    }
}

/// What the tab strip shows for one tab.
pub struct TabInfo {
    pub title: String,
    pub dirty: bool,
    pub board: bool,
    pub empty: bool,
}

impl Tabs {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn active(&self) -> usize {
        self.active
    }

    /// Parked documents (not the active one).
    pub fn parked_docs(&self) -> impl Iterator<Item = &Document> {
        self.slots.iter().flatten().filter_map(|t| t.doc.as_ref())
    }

    pub fn parked_docs_mut(&mut self) -> impl Iterator<Item = &mut Document> {
        self.slots.iter_mut().flatten().filter_map(|t| t.doc.as_mut())
    }
}

/// Labels of all tabs, in order.
pub fn infos(state: &AppState) -> Vec<TabInfo> {
    let info = |doc: Option<&Document>| match doc {
        Some(d) => TabInfo { title: d.title.clone(), dirty: d.dirty, board: d.board, empty: false },
        None => TabInfo { title: String::new(), dirty: false, board: false, empty: true },
    };
    (0..state.tabs.slots.len())
        .map(|i| if i == state.tabs.active { info(state.doc.as_ref()) } else { info(state.tabs.slots[i].as_ref().and_then(|t| t.doc.as_ref())) })
        .collect()
}

/// Take the active tab out of `AppState`.
fn park(state: &mut AppState) -> ParkedTab {
    if let Some(doc) = state.doc.as_mut() {
        state.engine.commit(doc, &mut state.history, state.time);
        state.autosave.snapshot_now(doc, &state.settings);
    }
    state.engine.cancel();
    state.text_editor.close();
    state.quick_menu.close();
    state.render.reset();
    state.thumbs.reset();
    state.compositor.reset();
    state.ink_cache.clear();
    ParkedTab {
        doc: state.doc.take(),
        history: std::mem::take(&mut state.history),
        selection: std::mem::take(&mut state.selection),
        view: std::mem::take(&mut state.view),
        sidebar: std::mem::take(&mut state.sidebar),
    }
}

fn unpark(state: &mut AppState, t: ParkedTab) {
    state.doc = t.doc;
    state.history = t.history;
    state.selection = t.selection;
    state.view = t.view;
    state.sidebar = t.sidebar;
}

/// Open an empty tab right of the current one and show it.
pub fn new_tab(state: &mut AppState) {
    let parked = park(state);
    let at = state.tabs.active;
    state.tabs.slots[at] = Some(parked);
    state.tabs.slots.insert(at + 1, None);
    state.tabs.active = at + 1;
}

/// Before a document is created or opened: use the current tab when it is
/// empty, else a new one.
pub fn prepare_for_document(state: &mut AppState) {
    if state.doc.is_some() {
        new_tab(state);
    }
}

pub fn switch_to(state: &mut AppState, index: usize) {
    if index == state.tabs.active || index >= state.tabs.slots.len() {
        return;
    }
    let parked = park(state);
    let from = state.tabs.active;
    state.tabs.slots[from] = Some(parked);
    let t = state.tabs.slots[index].take().expect("a parked tab");
    state.tabs.active = index;
    unpark(state, t);
}

/// Next (`+1`) or previous (`-1`) tab, wrapping around.
pub fn cycle(state: &mut AppState, dir: isize) {
    let n = state.tabs.slots.len() as isize;
    if n > 1 {
        let to = (state.tabs.active as isize + dir).rem_euclid(n) as usize;
        switch_to(state, to);
    }
}

/// The active tab's document was closed: remove the tab (keeping at least
/// one) and show its right neighbor, else the left one.
pub fn remove_active(state: &mut AppState) {
    if state.tabs.slots.len() <= 1 {
        return;
    }
    let at = state.tabs.active;
    state.tabs.slots.remove(at);
    let next = at.min(state.tabs.slots.len() - 1);
    let t = state.tabs.slots[next].take().expect("a parked tab");
    state.tabs.active = next;
    unpark(state, t);
}

/// Tab showing the file `path`, if any.
pub fn find_path(state: &AppState, path: &std::path::Path) -> Option<usize> {
    let same = |d: &Document| d.path.as_deref().is_some_and(|p| p == path);
    (0..state.tabs.slots.len()).find(|&i| {
        if i == state.tabs.active {
            state.doc.as_ref().is_some_and(same)
        } else {
            state.tabs.slots[i].as_ref().and_then(|t| t.doc.as_ref()).is_some_and(same)
        }
    })
}

/// A parked tab with unsaved changes.
pub fn first_dirty_parked(state: &AppState) -> Option<usize> {
    (0..state.tabs.slots.len()).find(|&i| {
        i != state.tabs.active && state.tabs.slots[i].as_ref().and_then(|t| t.doc.as_ref()).is_some_and(|d| d.dirty)
    })
}
