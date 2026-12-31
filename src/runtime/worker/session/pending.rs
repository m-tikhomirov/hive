//! Poll hosted peer and knowledge calls alongside provider frames and lifecycle controls.
use super::{IncomingFrame, Result, ServerMethod, SessionLoop, outgoing};
#[cfg(feature = "comb")]
use crate::runtime::{api, caller::Caller};
use serde_json::Value;
use std::{future::Future, pin::Pin, task::Poll};

pub(super) type Reply = Result<(Value, bool)>;
pub(super) struct Pending<'a> {
    id: Value,
    turn: String,
    future: Pin<Box<dyn Future<Output = Reply> + Send + 'a>>,
}
pub(super) async fn response(pending: &mut [Pending<'_>]) -> (usize, Reply) {
    std::future::poll_fn(|cx| {
        for (index, call) in pending.iter_mut().enumerate() {
            if let Poll::Ready(result) = call.future.as_mut().poll(cx) {
                return Poll::Ready((index, result));
            }
        }
        Poll::Pending
    })
    .await
}
fn hive_call(name: &str) -> bool {
    name.starts_with("hive_") && name != "hive_combs"
}
impl SessionLoop<'_> {
    async fn reject_busy_tool(&mut self, frame: &IncomingFrame, name: &str) -> Result<()> {
        #[cfg(feature = "comb")]
        let params = frame.params();
        #[cfg(not(feature = "comb"))]
        let _ = name;
        let value = super::response(Err(super::Error::agent_busy(
            "Agent is interrupting or already has eight pending remote or Comb calls.",
        )));
        #[cfg(feature = "comb")]
        let value = if hive_call(name) {
            value
        } else {
            api::value(api::ValueError {
                error: self
                    .execution
                    .shared
                    .busy_knowledge(self.execution.id, name, params.arguments())
                    .await,
            })
        };
        self.rpc
            .send(outgoing::tool_reply(frame.raw_id(), &value, false))
            .await?;
        Ok(())
    }
    fn local_call(&self, name: &str, args: &Value) -> bool {
        let (Some(local), Some(target)) =
            (self.execution.shared.local_slot, args["target"].as_str())
        else {
            return false;
        };
        matches!(
            name,
            "hive_read" | "hive_status" | "hive_terminate" | "hive_send"
        ) && target
            .strip_prefix("artifact:")
            .unwrap_or(target)
            .parse::<crate::federation::id::Id>()
            .is_ok_and(|id| id.issuer == local)
    }
    async fn saturated(&mut self, frame: &IncomingFrame, name: &str) -> Result<bool> {
        if !self.interrupt_sent && name == "hive_agents" {
            match self
                .execution
                .shared
                .local_listing(frame.params().arguments())
                .await
            {
                Ok(true) => return Ok(false),
                Ok(false) => {}
                Err(error) => {
                    let value = super::response(Err(error));
                    self.rpc
                        .send(outgoing::tool_reply(frame.raw_id(), &value, false))
                        .await?;
                    return Ok(true);
                }
            }
        }
        self.reject_busy_tool(frame, name).await?;
        Ok(true)
    }
    pub(super) async fn start_tool(&mut self, frame: &IncomingFrame) -> Result<bool> {
        let params = frame.params();
        let Some(name) = params.raw_tool().as_str() else {
            return Ok(false);
        };
        if !crate::runtime::tool_registry::deferred(name, params.arguments())
            || !frame.has_id()
            || frame.method() != Some(&ServerMethod::ToolCall)
        {
            return Ok(false);
        }
        let matching = self.active.as_ref().is_some_and(|active| {
            params.thread_id() == Some(self.thread_id) && params.turn_id() == Some(&active.turn_id)
        });
        if self.rpc.antigravity() && !matching {
            return Ok(false);
        }
        if !self.rpc.codex() && (self.interrupt_sent || !matching) {
            // The codec may already have retired a callback that was queued to
            // this worker. Never send an unknown-ID reply into the next turn.
            self.rpc.forget_tool(frame.raw_id().clone()).await?;
            return Ok(true);
        }
        let Some(active) = self.active.as_ref() else {
            return Ok(false);
        };
        if !matching || self.local_call(name, params.arguments()) {
            return Ok(false);
        }
        if self.interrupt_sent || self.pending_tools.len() >= 8 {
            return self.saturated(frame, name).await;
        }
        let turn = active.turn_id.clone();
        let future: Pin<Box<dyn Future<Output = Reply> + Send + '_>> = if hive_call(name) {
            let frame = frame.clone();
            let execution = self.execution;
            Box::pin(async move {
                let result = super::frames::dispatch_tool(execution, frame.params())
                    .await?
                    .into_result();
                let ok = result.is_ok();
                Ok((super::response(result), ok))
            })
        } else {
            #[cfg(not(feature = "comb"))]
            return Ok(false);
            #[cfg(feature = "comb")]
            {
                let native = params
                    .call_id()
                    .map_or_else(|| frame.raw_id().clone(), api::value);
                let id = crate::runtime::tool_registry::request_id(
                    self.execution.execution,
                    &turn,
                    &native,
                );
                let caller = Caller::Agent {
                    id: self.execution.id.into(),
                    execution: self.execution.execution.into(),
                    turn: Some(turn.clone()),
                };
                let shared = self.execution.shared.clone();
                let name = name.to_owned();
                let args = params.arguments().clone();
                Box::pin(async move {
                    let result = shared.comb_call(caller, name, args, id).await;
                    let success = result.is_ok();
                    let value =
                        result.unwrap_or_else(|error| api::value(api::ValueError { error }));
                    Ok((value, success))
                })
            }
        };
        self.pending_tools.push(Pending {
            id: frame.raw_id().clone(),
            turn,
            future,
        });
        Ok(true)
    }
    pub(super) async fn finish_tool(&mut self, index: usize, result: Reply) -> Result<()> {
        let pending = self.pending_tools.swap_remove(index);
        if self.interrupt_sent
            || self
                .active
                .as_ref()
                .is_none_or(|a| a.turn_id != pending.turn)
        {
            return self.rpc.forget_tool(pending.id).await;
        }
        let (value, success) = result?;
        self.rpc
            .send(outgoing::tool_reply(&pending.id, &value, success))
            .await
    }
    pub(super) async fn abandon_tools(&mut self) -> Result<()> {
        let pending = std::mem::take(&mut self.pending_tools);
        for call in pending {
            let id = call.id.clone();
            drop(call);
            self.rpc.forget_tool(id).await?;
        }
        Ok(())
    }
}
