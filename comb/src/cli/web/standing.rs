//! What people have reviewed, and what waits for them. Comb's list only says it of summaries,
//! so each page is read once, and what it says is remembered until its content changes.
use comb::{
    Result,
    error::value,
    store::{Document, Summary},
    values::{ContentHash, EvidenceId, Slug},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

#[derive(Serialize)]
struct Listed {
    #[serde(flatten)]
    summary: Summary,
    reviewed: bool,
    waits: bool,
    /// False while this content has not been read yet. Until then, the others claim nothing.
    known: bool,
}

#[derive(Serialize)]
struct Opened {
    #[serde(flatten)]
    document: Document,
    reviewed: bool,
    waits: bool,
    unreviewed: Vec<EvidenceId>,
}

/// A page as Comb replies with it, and what of it waits for a person.
pub(super) fn opened(reply: Value) -> Result<Value> {
    let document: Document = serde_json::from_value(reply)?;
    let unreviewed = document
        .page
        .reviewed_evidence()
        .filter(|(_, reviewed)| !reviewed)
        .map(|(entry, _)| entry.metadata.authored.id.clone())
        .collect();
    value(Opened {
        reviewed: document.page.reviewed(),
        waits: document.page.awaits_review(&document.slug)?,
        unreviewed,
        document,
    })
}

/// What became of reading a page, as long as Comb lists the same content.
struct Standing {
    listed: ContentHash,
    read: Read,
    at: Instant,
}

enum Read {
    /// The page may already say something else than what Comb listed.
    Page {
        hash: ContentHash,
        reviewed: bool,
        waits: bool,
    },
    /// Somebody has to find out what is wrong with it.
    Failed,
    Gone,
}

impl Read {
    fn of(slug: &Slug, reply: Value) -> Result<Self> {
        let Document { hash, page, .. } = serde_json::from_value(reply)?;
        Ok(Self::Page {
            reviewed: page.reviewed(),
            waits: page.awaits_review(slug)?,
            hash,
        })
    }
}

#[derive(Default)]
pub(super) struct Standings(HashMap<Slug, Standing>);

impl Standings {
    /// Pages to read: first those that nobody has read yet, then those that failed or changed
    /// at that moment, beginning with the one that was read the longest time ago.
    pub(super) fn unread(&self, pages: &[Summary]) -> Vec<Summary> {
        let mut unread: Vec<_> = pages
            .iter()
            .map(|page| (self.of(page), page))
            .filter(|(standing, page)| !standing.is_some_and(|standing| standing.settles(page)))
            .collect();
        unread.sort_by_key(|(standing, _)| standing.map(|standing| standing.at));
        unread.into_iter().map(|(_, page)| page.clone()).collect()
    }

    pub(super) fn learn(&mut self, listed: Summary, reply: Result<Value>) {
        let read = reply.and_then(|reply| Read::of(&listed.slug, reply));
        let read = read.unwrap_or_else(|error| {
            if error.is_not_found() {
                return Read::Gone;
            }
            if self.of(&listed).is_none() {
                error.log_diagnostic();
            }
            Read::Failed
        });
        let standing = Standing {
            listed: listed.hash,
            read,
            at: Instant::now(),
        };
        self.0.insert(listed.slug, standing);
    }

    /// The reply about all pages.
    pub(super) fn list(&mut self, pages: Vec<Summary>) -> Result<Value> {
        let present: HashSet<Slug> = pages.iter().map(|page| page.slug.clone()).collect();
        self.0.retain(|slug, _| present.contains(slug));
        let listed = pages.into_iter().filter_map(|page| self.listed(page));
        value(listed.collect::<Vec<_>>())
    }

    /// None for a page that is not there any more.
    fn listed(&self, mut summary: Summary) -> Option<Listed> {
        let standing = self.of(&summary);
        let (reviewed, waits) = match standing.map(|standing| &standing.read) {
            None => (false, false),
            Some(Read::Failed) => (false, true),
            Some(Read::Gone) => return None,
            Some(Read::Page {
                hash,
                reviewed,
                waits,
            }) => {
                let found = (*reviewed, *waits);
                summary.hash = hash.clone();
                found
            }
        };
        Some(Listed {
            known: standing.is_some(),
            reviewed,
            waits,
            summary,
        })
    }

    fn of(&self, page: &Summary) -> Option<&Standing> {
        self.0
            .get(&page.slug)
            .filter(|standing| standing.listed == page.hash || standing.settles(page))
    }
}

impl Standing {
    /// Whether exactly the listed content was read.
    fn settles(&self, page: &Summary) -> bool {
        matches!(&self.read, Read::Page { hash, .. } if *hash == page.hash)
    }
}

#[cfg(test)]
mod tests;
