//! Read-only text uses Kit's selection layer, already mounted by the window root.
use super::Dashboard;
use gpui_kit::{SharedString, base::SelectableText};
use std::hash::{Hash, Hasher};

impl Dashboard {
    pub(super) fn text(&self, text: impl Into<SharedString>) -> SelectableText {
        // Include content so refreshed text cannot inherit an old selection.
        // The index distinguishes repeated labels within the same frame.
        let text = text.into();
        let index = self.text_index.get();
        self.text_index.set(index + 1);
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hash);
        SelectableText::new(
            SharedString::from(format!("read-only-text-{index}-{:016x}", hash.finish())),
            text,
        )
    }
}
