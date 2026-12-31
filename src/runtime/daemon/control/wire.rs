//! Canonical control encoding; committed replay trees keep their owned fast path.
use crate::{
    error::Result,
    native_sandbox::Report,
    runtime::{api, live, provider},
};
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Payload {
    Core(api::Response),
    Probe(Report),
    Acp(crate::runtime::antigravity_canary::Report),
    Live(live::Page),
    Usage(api::UsageReply<Vec<provider::usage::Report>>),
    Tree(api::TreeReply<api::Response>),
    Attach(api::AttachReply<api::Response>),
    Error(api::ErrorResponse),
}

pub(super) struct Output {
    payload: Payload,
    metadata: api::ControlReply,
}
impl Output {
    pub(super) async fn project(
        self,
        reader: &crate::runtime::reader::Reader,
        tree: Option<bool>,
    ) -> Result<Self> {
        if let Payload::Live(mut page) = self.payload {
            if page.items.iter().any(|item| item.turn_id.is_some()) {
                page = reader
                    .directory(move |queries| {
                        let scope =
                            crate::runtime::distributed::Scope::read(queries.distributed())?;
                        for item in &mut page.items {
                            if let Some(native) = item.turn_id.take() {
                                // A preview may beat the durable turn-start binding. The
                                // viewer closes unattributed live entries on turn finish.
                                item.turn_id = scope.turn(&item.execution, &native)?;
                            }
                        }
                        Ok(page)
                    })
                    .await?;
            }
            return Ok(Self::core(
                api::Response::Recorded(api::value(page)),
                self.metadata,
            ));
        }
        let mut value = reader.project(encode(Ok(self), None)).await?;
        if let Some(combined) = tree {
            value = reader
                .directory(move |q| {
                    crate::runtime::distributed::Scope::read(q.distributed())?
                        .combined_tree(value, combined)
                })
                .await?;
        }
        Ok(Self::core(
            api::Response::Recorded(value),
            api::ControlReply::default(),
        ))
    }
    pub(super) fn plain(payload: impl Into<Payload>) -> Self {
        Self {
            payload: payload.into(),
            metadata: api::ControlReply::default(),
        }
    }
    pub(super) fn core(payload: api::Response, metadata: api::ControlReply) -> Self {
        Self {
            payload: Payload::Core(payload),
            metadata,
        }
    }
}

macro_rules! payload_from {
    ($($variant:ident($kind:ty)),+ $(,)?) => {
        $(impl From<$kind> for Payload {
            fn from(payload: $kind) -> Self { Self::$variant(payload) }
        })+
    };
}
payload_from! {
    Probe(Report), Acp(crate::runtime::antigravity_canary::Report), Live(live::Page), Error(api::ErrorResponse),
    Usage(api::UsageReply<Vec<provider::usage::Report>>),
    Tree(api::TreeReply<api::Response>), Attach(api::AttachReply<api::Response>),
}

pub(super) fn encode(result: Result<Output>, request_id: Option<String>) -> Value {
    let mut output = match result {
        Ok(output) => output,
        Err(error) => Output::plain(api::ErrorResponse { error }),
    };
    if request_id.is_some() {
        output.metadata.request_id = request_id;
    }
    match output.payload {
        Payload::Core(api::Response::Recorded(value)) => recorded(value, output.metadata),
        payload => api::value(output.metadata.with_payload(payload)),
    }
}

fn recorded(mut response: Value, metadata: api::ControlReply) -> Value {
    if metadata.is_empty() {
        return response;
    }
    let Value::Object(fields) = api::value(metadata) else {
        unreachable!("control decorations serialize as an object");
    };
    #[expect(clippy::expect_used, reason = "Decorated replies are objects.")]
    response
        .as_object_mut()
        .expect("control replies are objects")
        .extend(fields);
    response
}

#[cfg(test)]
mod tests;
