//! What a person has reviewed of a page, and what still waits for one.
use super::{Entry, Page};
use crate::{
    Result,
    values::{Prefix, Slug},
};

impl Page {
    /// Every piece of evidence, newest first, and whether a person wrote or reviewed it.
    pub fn reviewed_evidence(&self) -> impl Iterator<Item = (&Entry, bool)> {
        let start = self.reviewed_start();
        self.timeline
            .iter()
            .enumerate()
            .map(move |(position, entry)| {
                let reviewed = entry.metadata.owned().actor().is_human()
                    || start.is_some_and(|start| position >= start);
                (entry, reviewed)
            })
    }

    /// Whether a person wrote or reviewed all of it, the summary and every piece of evidence.
    pub fn reviewed(&self) -> bool {
        self.verified() && self.reviewed_evidence().all(|(_, reviewed)| reviewed)
    }

    /// Whether a person should look at this page. A proposal waits for its decision. A note
    /// needs nobody once its present content is part of other pages.
    pub fn awaits_review(&self, slug: &Slug) -> Result<bool> {
        if Prefix::is_review(slug) {
            return Ok(self.metadata.owned().decision().is_none());
        }
        Ok(!self.reviewed() && (!Prefix::is_inbox(slug) || self.inbox_pending()?))
    }
}
