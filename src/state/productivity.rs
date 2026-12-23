//! Productivity panel state: request chaining, favorites/pinned/tag
//! filtering, bulk edit and the faker catalog. Favorites, pins and the
//! chain persist in the session; filters, selection and drafts are
//! transient panel state.

use std::collections::HashSet;

use nyawit_core::productivity::{ChainStep, RequestFilter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProductivityTab {
    #[default]
    Requests,
    Chain,
    Bulk,
    Faker,
}

impl ProductivityTab {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Requests, "Request"),
        (Self::Chain, "Chain"),
        (Self::Bulk, "Bulk edit"),
        (Self::Faker, "Faker"),
    ];
}

/// One finished chain step, as shown under the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainOutcome {
    pub name: String,
    pub status: u16,
    pub note: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProductivityState {
    pub open: bool,
    pub tab: ProductivityTab,
    /// `request_key`s, persisted.
    pub favorites: HashSet<String>,
    pub pinned: HashSet<String>,
    /// The visual chain, persisted.
    pub chain: Vec<ChainStep>,
    pub filter: RequestFilter,
    /// Checked requests for bulk edit / adding to the chain.
    pub selected: HashSet<String>,
    // Bulk-edit draft.
    pub bulk_add_tags: String,
    pub bulk_remove_tags: String,
    pub bulk_header_name: String,
    pub bulk_header_value: String,
    pub bulk_remove_header: String,
    pub bulk_url_from: String,
    pub bulk_url_to: String,
    /// Empty keeps each request's method.
    pub bulk_method: String,
    pub note: Option<String>,
    pub chain_running: bool,
    pub chain_outcomes: Vec<ChainOutcome>,
    /// Faker preview values, regenerated on open and on demand so the
    /// panel does not flicker new values every frame.
    pub faker_preview: Vec<(String, String, String)>,
}

impl ProductivityState {
    pub fn refresh_faker_preview(&mut self) {
        self.faker_preview = nyawit_core::template::DYNAMIC_TOKENS
            .iter()
            .map(|(token, description)| {
                (
                    (*token).to_owned(),
                    (*description).to_owned(),
                    nyawit_core::template::substitute(&format!("{{{{{token}}}}}"), None),
                )
            })
            .collect();
    }
}
