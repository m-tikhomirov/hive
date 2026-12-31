use super::Response;
use super::actions::MutationAction;
use crate::{
    Comb, Result,
    page::Decision,
    service::auth::Authority,
    store::{Consolidate, ReviewedWrite, Write},
    values::{ContentHash, Slug},
};

enum PreparedAction<'a> {
    Put(&'a Slug, &'a str, Option<&'a ContentHash>, Write<'a>),
    Append(
        &'a Slug,
        &'a str,
        &'a str,
        Option<&'a str>,
        Option<&'a ContentHash>,
        Write<'a>,
    ),
    Capture(&'a str, Write<'a>),
    Promote(&'a Slug, &'a ContentHash, ReviewedWrite<'a>),
    ReplayPromotion(&'a Slug, &'a ContentHash, Write<'a>),
    ReplayDecision(&'a Slug, &'a ContentHash, Decision, &'a str, Write<'a>),
    Consolidate(&'a Consolidate, Write<'a>),
    Decide(
        &'a Slug,
        &'a ContentHash,
        Decision,
        &'a str,
        ReviewedWrite<'a>,
    ),
    Remove(&'a Slug, &'a ContentHash, Write<'a>),
}

pub(crate) struct PreparedMutation<'a>(PreparedAction<'a>);

pub(crate) trait MutationPreparation<'op> {
    fn prepare<'a>(self, authority: &'a Authority) -> Result<PreparedMutation<'a>>
    where
        'op: 'a;
}
impl<'op> MutationPreparation<'op> for MutationAction<'op> {
    fn prepare<'a>(self, authority: &'a Authority) -> Result<PreparedMutation<'a>>
    where
        'op: 'a,
    {
        let required = self.required();
        let meta = self.metadata();
        let write =
            || -> Result<_> { Ok(authority.permit(required)?.write(meta.request_id, meta.run)) };
        // Losing a bridge role prevents new decisions. An authenticated
        // agent can still resolve an earlier receipt for its own principal.
        // Neither replay action owns a ReviewedWrite or can publish a change.
        let replay_only =
            !authority.reviewer && matches!(authority.actor(), crate::Actor::Agent { .. });
        let prior = || authority.write(meta.request_id, meta.run);
        Ok(PreparedMutation(match self {
            Self::Promote(slug, expected, _) if replay_only => {
                PreparedAction::ReplayPromotion(slug, expected, prior())
            }
            Self::Decide(slug, expected, decision, reason, _) if replay_only => {
                PreparedAction::ReplayDecision(slug, expected, decision, reason, prior())
            }
            Self::Promote(slug, expected, _) => PreparedAction::Promote(
                slug,
                expected,
                authority.reviewed_write(meta.request_id, meta.run)?,
            ),
            Self::Decide(slug, expected, decision, reason, _) => PreparedAction::Decide(
                slug,
                expected,
                decision,
                reason,
                authority.reviewed_write(meta.request_id, meta.run)?,
            ),
            Self::Put(slug, markdown, expected, _) => {
                PreparedAction::Put(slug, markdown, expected, write()?)
            }
            Self::Append(slug, text, source, summary, expected, _) => {
                PreparedAction::Append(slug, text, source, summary, expected, write()?)
            }
            Self::Capture(text, _) => PreparedAction::Capture(text, write()?),
            Self::Consolidate(request, _) => PreparedAction::Consolidate(request, write()?),
            Self::Remove(slug, expected, _) => PreparedAction::Remove(slug, expected, write()?),
        }))
    }
}

impl PreparedMutation<'_> {
    fn target(&self) -> Option<&Slug> {
        match &self.0 {
            PreparedAction::Put(slug, ..)
            | PreparedAction::Append(slug, ..)
            | PreparedAction::Promote(slug, ..)
            | PreparedAction::Decide(slug, ..)
            | PreparedAction::Remove(slug, ..) => Some(slug),
            PreparedAction::ReplayPromotion(..)
            | PreparedAction::ReplayDecision(..)
            | PreparedAction::Capture(..)
            | PreparedAction::Consolidate(..) => None,
        }
    }
    pub(crate) fn execute(self, comb: &mut Comb) -> Result<Response> {
        // Receipt replay precedes all access to a possibly recreated removal target.
        if let PreparedAction::Remove(slug, expected, write) = &self.0
            && let Some(removed) = comb.replay_remove(slug, expected, write)?
        {
            return Ok(Response::from(removed));
        }
        if let Some(slug) = self.target() {
            comb.reconcile(slug)?;
        }
        match self.0 {
            PreparedAction::ReplayPromotion(slug, expected, write) => Ok(Response::from(
                comb.replay_promotion(slug, expected, &write)?,
            )),
            PreparedAction::ReplayDecision(slug, expected, decision, reason, write) => {
                Ok(Response::from(comb.replay_decision(
                    slug,
                    expected,
                    crate::store::ReviewDecision { decision, reason },
                    &write,
                )?))
            }
            PreparedAction::Put(slug, markdown, expected, write) => Ok(Response::from(
                comb.put_markdown(slug, markdown, expected, &write)?,
            )),
            PreparedAction::Append(slug, text, source, summary, expected, write) => {
                Ok(Response::from(comb.append(
                    slug,
                    crate::store::AppendEvidence {
                        text,
                        source,
                        compiled: summary,
                        expected,
                    },
                    &write,
                )?))
            }
            PreparedAction::Capture(text, write) => Ok(Response::from(comb.capture(text, &write)?)),
            PreparedAction::Promote(slug, expected, write) => {
                Ok(Response::from(comb.promote(slug, expected, &write)?))
            }
            PreparedAction::Consolidate(request, write) => {
                Ok(Response::from(comb.consolidate(request, &write)?))
            }
            PreparedAction::Decide(slug, expected, decision, reason, write) => {
                Ok(Response::from(comb.decide(
                    slug,
                    expected,
                    crate::store::ReviewDecision { decision, reason },
                    &write,
                )?))
            }
            PreparedAction::Remove(slug, expected, write) => {
                Ok(Response::from(comb.remove(slug, expected, &write)?))
            }
        }
    }
}
