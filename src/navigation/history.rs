//! The navigation history, replacing the browser's History API.
//!
//! Each entry keeps a snapshot of its page, so going back restores it
//! without a request, like the browser client does on `popstate`. The
//! history lives in memory unless the app persists it
//! ([`crate::Client::persist_history`]); `encryptHistory` pages are then
//! only written to an encrypted storage. `clearHistory` drops every entry
//! but the current one.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::protocol::Page;

/// A history entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// The page snapshot.
    pub page: Page,
    /// State the view chose to remember (scroll position, input values...),
    /// restored when the user comes back.
    #[serde(default)]
    pub remembered: Map<String, Value>,
}

/// The navigation history.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    entries: Vec<HistoryEntry>,
    index: usize,
}

impl History {
    /// An empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current entry.
    pub fn current(&self) -> Option<&HistoryEntry> {
        self.entries.get(self.index)
    }

    /// The current entry, mutably.
    pub fn current_mut(&mut self) -> Option<&mut HistoryEntry> {
        self.entries.get_mut(self.index)
    }

    /// Push a page, dropping the entries after the current one.
    pub fn push(&mut self, page: Page) {
        if !self.entries.is_empty() {
            self.entries.truncate(self.index + 1);
        }
        self.entries.push(HistoryEntry {
            page,
            remembered: Map::new(),
        });
        self.index = self.entries.len() - 1;
    }

    /// Replace the current entry's page, keeping its remembered state.
    pub fn replace(&mut self, page: Page) {
        match self.current_mut() {
            Some(entry) => entry.page = page,
            None => self.push(page),
        }
    }

    /// Go back one entry.
    pub fn back(&mut self) -> Option<&HistoryEntry> {
        if self.can_go_back() {
            self.index -= 1;
            self.current()
        } else {
            None
        }
    }

    /// Go forward one entry.
    pub fn forward(&mut self) -> Option<&HistoryEntry> {
        if self.can_go_forward() {
            self.index += 1;
            self.current()
        } else {
            None
        }
    }

    /// Whether there's an entry to go back to.
    pub fn can_go_back(&self) -> bool {
        self.index > 0 && !self.entries.is_empty()
    }

    /// Whether there's an entry to go forward to.
    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }

    /// Drop every entry but the current one (`clearHistory`, logout).
    pub fn clear(&mut self) {
        if let Some(current) = self.entries.get(self.index).cloned() {
            self.entries = vec![current];
        } else {
            self.entries.clear();
        }
        self.index = 0;
    }

    /// The history without the pages marked `encryptHistory`, to store
    /// somewhere unencrypted. The current entry stays current if kept, or
    /// the closest earlier one becomes current.
    pub fn without_encrypted_pages(&self) -> History {
        let mut kept = Vec::new();
        let mut index = 0;
        for (position, entry) in self.entries.iter().enumerate() {
            if entry.page.encrypt_history {
                continue;
            }
            if position <= self.index {
                index = kept.len();
            }
            kept.push(entry.clone());
        }
        History {
            entries: kept,
            index,
        }
    }

    /// Whether the history is valid: an index inside the entries.
    pub(crate) fn is_consistent(&self) -> bool {
        if self.entries.is_empty() {
            self.index == 0
        } else {
            self.index < self.entries.len()
        }
    }

    /// Drop every entry.
    pub fn reset(&mut self) {
        self.entries.clear();
        self.index = 0;
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the history is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str) -> Page {
        Page {
            component: "P".into(),
            url: url.into(),
            ..Page::default()
        }
    }

    #[test]
    fn navigates_back_and_forward() {
        let mut history = History::new();
        history.push(page("/a"));
        history.push(page("/b"));
        history.push(page("/c"));

        assert_eq!(history.back().unwrap().page.url, "/b");
        assert_eq!(history.back().unwrap().page.url, "/a");
        assert!(history.back().is_none());
        assert_eq!(history.forward().unwrap().page.url, "/b");
    }

    #[test]
    fn pushing_drops_forward_entries() {
        let mut history = History::new();
        history.push(page("/a"));
        history.push(page("/b"));
        history.back();
        history.push(page("/c"));

        assert_eq!(history.len(), 2);
        assert!(!history.can_go_forward());
        assert_eq!(history.current().unwrap().page.url, "/c");
    }

    #[test]
    fn replace_keeps_remembered_state() {
        let mut history = History::new();
        history.push(page("/a"));
        history
            .current_mut()
            .unwrap()
            .remembered
            .insert("scroll".into(), 10.into());
        history.replace(page("/a?x=1"));

        let current = history.current().unwrap();
        assert_eq!(current.page.url, "/a?x=1");
        assert_eq!(current.remembered["scroll"], 10);
    }

    #[test]
    fn clearing_keeps_only_the_current_entry() {
        let mut history = History::new();
        history.push(page("/a"));
        history.push(page("/b"));
        history.clear();

        assert_eq!(history.len(), 1);
        assert!(!history.can_go_back());
        assert_eq!(history.current().unwrap().page.url, "/b");
    }
}
