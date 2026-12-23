use crate::app::AppState;
use crate::ui::theme::TEXT_MD;
use crate::ui::tree_label::Measured;

use super::model::{self, Row};
use super::row;

/// The tree's rows with their labels measured, rebuilt only when the
/// tree generation (or the cheap shape/spinner signature) changes and
/// re-fitted only when the width does.
#[derive(Debug, Clone, Default)]
pub struct TreeCache {
    key: Option<TreeKey>,
    width_bits: Option<u32>,
    lines: Vec<Line>,
}

/// What the cached rows were built from. `generation` is bumped by
/// `update` for every message that can change the tree; the shape
/// counts catch direct structural mutation (boot, reloads, tests)
/// between messages; the spinner signature flips when a lazy folder
/// load crosses the spinner delay, which no message announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TreeKey {
    generation: u64,
    collections: usize,
    groups: usize,
    requests: usize,
    expanded: usize,
    expanded_examples: usize,
    collection_files: usize,
    spinner: u64,
}

fn tree_key(state: &AppState) -> TreeKey {
    // Folder loads in flight, and which of them show the spinner yet:
    // hashed over the (small) loading set only.
    let mut spinner: u64 = 0;
    for id in state.lazy.loading_groups.keys() {
        let mut one = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash as _, Hasher as _};
        (id, crate::app::lazy::spinner_visible(state, id)).hash(&mut one);
        spinner = spinner.wrapping_add(one.finish());
    }
    TreeKey {
        generation: state.tree_generation.get(),
        collections: state.collections.len(),
        groups: state.groups.len(),
        requests: state.requests.values().map(Vec::len).sum(),
        expanded: state.sidebar.expanded.len(),
        expanded_examples: state.sidebar.expanded_examples.len(),
        collection_files: state.sidebar.collection_files.len(),
        spinner,
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    pub row: Row,
    pub label: Measured,
    /// The label cut to the current width, or `None` when it fits whole.
    pub fitted: Option<String>,
}

impl TreeCache {
    pub fn sync(&mut self, state: &AppState) -> &[Line] {
        let key = tree_key(state);
        if self.key != Some(key) {
            self.lines = model::rows(state)
                .into_iter()
                .map(|row| Line {
                    label: Measured::new(row.name.clone(), TEXT_MD, row::face(&row)),
                    row,
                    fitted: None,
                })
                .collect();
            self.key = Some(key);
            self.width_bits = None;
        }
        let width = crate::state::session::clamp_sidebar_width(state.sidebar_width);
        if self.width_bits != Some(width.to_bits()) {
            for line in &mut self.lines {
                line.fitted = line.label.fitted(row::label_budget(&line.row, width));
            }
            self.width_bits = Some(width.to_bits());
        }
        &self.lines
    }
}
