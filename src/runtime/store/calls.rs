//! Retained replies for external sends and joined members. Other internal turns skip these
//! writes.
mod projection;
pub(super) mod queries;
use super::{Agent, EventKind, Queries, Store, api, rows, sql::FromRow as _};
use crate::{
    error::{Error, Result},
    runtime::domain::{DeliveryMode, MessageState},
};
use rusqlite::params;
use serde_json::Value;

// The queue-count SQL reads one extra row; report values above 10,000 as inexact.
const QUEUE_COUNT_LIMIT: u64 = 10_000;

crate::runtime::domain::wire_enum!(AssistantPhase { FinalAnswer => "final_answer" });

impl Store {
    pub fn track_call(&self, id: &str) -> Result<()> {
        self.execute_cached(queries::TRACK_CALL, params![id, super::convert::now()?])?;
        Ok(())
    }

    pub fn assistant_output(
        &self,
        agent: &Agent,
        message: Option<&str>,
        data: Value,
        model_text: bool,
    ) -> Result<()> {
        let metadata = projection::read(&data);
        let turn = metadata.turn_id.map(str::to_owned);
        let final_answer =
            metadata.phase.map(AssistantPhase::parse) == Some(AssistantPhase::FinalAnswer);
        let text = metadata.text.is_some();
        let join_text = (self.joins_possible.get() && model_text && message.is_some())
            .then(|| metadata.text.map(str::to_owned))
            .flatten();
        let remote = if self.installation.is_some()
            && model_text
            && let Some(id) = message
            && self.sql().query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_inbound WHERE message=?1 AND external=1)",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
            metadata.text.map(|text| serde_json::json!({"text":text}))
        } else {
            None
        };
        // History uses its own text-only artifact. It never shares a
        // range authorization or provider event with a message-bound caller.
        let verified = self.installation.is_some()
            && model_text
            && text
            && self.sql().query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_exports WHERE agent=?1)",
                [&agent.id],
                |r| r.get::<_, bool>(0),
            )?;
        let large = if verified
            && data.to_string().len() > crate::runtime::store::events::INLINE_EVENT_BYTES
        {
            metadata.text.map(|text| serde_json::json!({"text":text}))
        } else {
            None
        };
        let mut stored = self.record_event(agent, EventKind::AssistantMessage, data)?;
        if verified {
            // This row also vouches for an inline reply. Older events and
            // provider-generated notices lack the marker and stay local.
            let id = match large {
                Some(output) => Some(
                    self.publish_artifact(
                        &output,
                        output.to_string().len(),
                        Some(&agent.id),
                        None,
                    )?
                    .0,
                ),
                None => None,
            };
            self.execute_cached("INSERT INTO dh_history_outputs(event,artifact,agent) SELECT max(seq),?2,?1 FROM events WHERE agent=?1",params![agent.id,id])?;
        }
        // Never serve ranges of the native provider event. Its thread, turn
        // and aggregation metadata are private to this installation.
        if let Some(data) = remote {
            stored = data.to_string();
            if stored.len() > 16384 {
                let (id, bytes) =
                    self.publish_artifact(&data, stored.len(), Some(&agent.id), None)?;
                stored = serde_json::json!({"artifact":{"id":id,"bytes":bytes}}).to_string();
            }
        }
        if let Some(message) = message.filter(|_| model_text && text) {
            let updated = self.execute_cached(
                queries::ASSISTANT_OUTPUT,
                params![
                    stored,
                    final_answer,
                    message,
                    agent.execution_id,
                    turn,
                    agent.id
                ],
            )?;
            if updated == 1
                && let Some(text) = join_text
            {
                self.join_output(message, &text, final_answer)?;
            }
        }
        Ok(())
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "These independently persisted message flags are decoded and validated separately."
)] // Independent persisted flags, validated at the boundary.
struct Saved {
    result: api::MessageResult,
    sequence: i64,
    startup: bool,
    redirect: bool,
    mode: DeliveryMode,
    expired: bool,
    tracked: bool,
    delivery_present: bool,
    schedule_integrity: Option<String>,
    output: Option<String>,
}

impl super::sql::FromRow for Saved {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let state: MessageState = r.get(1)?;
        Ok(Saved {
            result: api::MessageResult {
                held_for_build: None,
                message_id: String::new(),
                not_before: rows::optional_unsigned(r, 18)?,
                recipient: r.get(0)?,
                delivery_state: state,
                outcome: outcome(state),
                execution_id: r.get(6)?,
                thread_id: r.get(7)?,
                turn_id: r.get(8)?,
                delivery_error: r.get(9)?,
                events_after: rows::optional_unsigned(r, 12)?.map(|n| n.saturating_sub(1)),
                output: None,
                output_selection: if r.get::<_, Option<String>>(13)?.is_none() {
                    api::OutputSelection::NoText
                } else if r.get::<_, Option<bool>>(17)?.unwrap_or(false) {
                    api::OutputSelection::FinalAnswer
                } else {
                    api::OutputSelection::LastAssistantMessage
                },
                output_partial: state != MessageState::Completed,
                queued_ahead: None,
                queue_count_exact: state != MessageState::Scheduled,
                recipient_state: r.get(14)?,
                paused: r.get(15)?,
                active_input: r.get(16)?,
            },
            sequence: rows::nonnegative(r, 2)?,
            startup: r.get(3)?,
            redirect: r.get(4)?,
            mode: r.get(5)?,
            expired: r.get::<_, Option<bool>>(10)?.unwrap_or(false),
            delivery_present: r.get::<_, Option<String>>(20)?.is_some(),
            schedule_integrity: r.get(19)?,
            tracked: r.get::<_, Option<String>>(11)?.is_some(),
            output: r.get(13)?,
        })
    }
}

impl Queries {
    pub fn message_result(&self, id: &str) -> Result<api::MessageResult> {
        self.bound_result(id, 0)
    }
    pub(in crate::runtime) fn bound_result(
        &self,
        id: &str,
        peer: i64,
    ) -> Result<api::MessageResult> {
        let mut saved = self
            .query_opt_cached(queries::MESSAGE_RESULT, params![id, peer], Saved::read)?
            .ok_or_else(|| Error::unknown_message("No external message has this ID."))?;
        id.clone_into(&mut saved.result.message_id);
        self.finish_result(saved)
    }

    fn finish_result(&self, saved: Saved) -> Result<api::MessageResult> {
        if saved.schedule_integrity.is_some()
            || !saved.delivery_present
            || (saved.result.delivery_state == MessageState::Scheduled
                && !self
                    .scheduled_proof(&saved.result.message_id, "human")?
                    .valid)
        {
            return Err(Error::database_error(
                "Missing or inconsistent message delivery proof.",
            ));
        }
        if saved.startup || saved.mode != DeliveryMode::NextTurn {
            return Err(Error::unsupported_operation(
                "Only external next-turn and redirect sends have call results.",
            ));
        }
        if saved.expired {
            return Err(Error::result_expired(
                "Compaction expired this message's retained output.",
            ));
        }
        if !saved.tracked {
            return Err(Error::database_error(
                "Missing retained external message result.",
            ));
        }
        let mut result = saved.result;
        result.output = saved
            .output
            .map(|s| {
                serde_json::from_str(&s)
                    .map_err(|e| super::tasks::invalid_saved_output().with_source(e))
            })
            .transpose()?;
        if result.delivery_state == MessageState::Accepted {
            // The partial mailbox index bounds both matching rows and rank work.
            let ahead: u64 = self.query_row_cached(
                queries::QUEUE_RANK,
                params![
                    result.recipient,
                    saved.startup,
                    saved.redirect,
                    saved.sequence
                ],
                |r| rows::unsigned(r, 0),
            )?;
            result.queued_ahead = Some(ahead.min(QUEUE_COUNT_LIMIT));
            result.queue_count_exact = ahead <= QUEUE_COUNT_LIMIT;
        }
        if result.outcome == api::CallOutcome::Pending {
            result.held_for_build = self.recipient_hold(&result.recipient)?;
            if result.held_for_build.is_some() {
                result.outcome = api::CallOutcome::Held;
            }
        }
        Ok(result)
    }
}

pub(in crate::runtime) fn outcome(state: MessageState) -> api::CallOutcome {
    use api::CallOutcome;
    match state {
        MessageState::Scheduled
        | MessageState::Accepted
        | MessageState::Submitting
        | MessageState::Submitted => CallOutcome::Pending,
        MessageState::Completed => CallOutcome::Replied,
        MessageState::Interrupted | MessageState::Undeliverable | MessageState::StaleTurn => {
            CallOutcome::Cancelled
        }
        MessageState::Failed => CallOutcome::Failed,
        MessageState::Uncertain => CallOutcome::Uncertain,
    }
}

// Three disjoint index ranges bound work even when this message is first.
