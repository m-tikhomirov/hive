//! Wire-only records. A principal is relative to the authenticated slot.
//! No peer supplies a local caller, a provider turn or a private path.
use super::{Result, encode, id::Id, invalid};
use crate::runtime::api::{CallOutcome, OutputResponse};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Letter {
    pub collection: bool,
    pub not_before: Option<i64>,
    pub to: Id,
    pub from: Option<Id>,
    pub text: String,
    #[serde(deserialize_with = "hive_input::decode::objects")]
    pub files: Vec<Transfer>,
}
impl Letter {
    pub fn future(&self) -> bool {
        self.not_before
            .is_some_and(|at| at > crate::convert::capped_i64(crate::state::now()))
    }
}
pub(crate) const TRANSFER_LIMIT: usize = 256 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Transfer {
    pub name: String,
    pub bytes: usize,
    pub sha256: String,
    pub data: String,
}
impl Transfer {
    pub fn capture(name: String, bytes: &[u8]) -> Self {
        use base64::Engine as _;
        Self {
            name,
            bytes: bytes.len(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            data: super::B64.encode(bytes),
        }
    }
    pub fn unpack(&self) -> Result<Vec<u8>> {
        let data = super::binary(&self.data)?;
        if data.len() != self.bytes || self.sha256 != format!("{:x}", Sha256::digest(&data)) {
            return Err(invalid());
        }
        Ok(data)
    }
}
pub(crate) fn transfer_size(files: &[Transfer]) -> Result<i64> {
    if files.len() > crate::limits::MAX_FILES {
        return Err(invalid());
    }
    let mut bytes = 0usize;
    for file in files {
        bytes = bytes.checked_add(file.bytes).ok_or_else(invalid)?;
        if bytes > TRANSFER_LIMIT
            || file.data.len() != file.bytes.div_ceil(3) * 4
            || file.sha256.len() != 64
            || file.name.is_empty()
            || file.name.len() > 255
            || matches!(file.name.as_str(), "." | "..")
            || file.name.contains('/')
            || file.name.chars().any(char::is_control)
        {
            return Err(invalid());
        }
    }
    // Charge a minimum for every entry, including zero-length files.
    i64::try_from(bytes + files.len() * 1024).map_err(|e| invalid().with_source(e))
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Key {
    pub seq: i64,
    pub id: Id,
    pub digest: String,
}
impl Key {
    pub fn new(seq: i64, id: Id, letter: &Letter) -> Result<Self> {
        let digest = format!("{:x}", Sha256::digest(encode(&(seq, &id, letter))?));
        Ok(Self { seq, id, digest })
    }
    // Local corruption check, independent of the snapshot. Even a skip must
    // carry the original identity to recover a lost acceptance receipt.
    pub fn identity_check(
        &self,
        (message, sender): (&str, &str),
        to: &Id,
        text: &str,
        has_files: bool,
    ) -> Result<[u8; 32]> {
        Ok(Sha256::digest(encode(&(self, message, sender, to, text, has_files))?).into())
    }
    pub fn verify(&self, letter: Option<&Letter>) -> Result<()> {
        if self.seq < 1
            || self.digest.len() != 64
            || !self
                .digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || letter.is_some_and(|l| {
                l.not_before.is_some_and(|n| n < 0) || l.text.is_empty() || l.text.len() > 65536
            })
        {
            return Err(invalid());
        }
        if let Some(l) = letter {
            transfer_size(&l.files)?;
        }
        if let Some(l) = letter
            && &Self::new(self.seq, self.id.clone(), l)? != self
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope {
    pub key: Key,
    // A skip commits the original identity without sending the body.
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub letter: Option<Letter>,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Decision {
    Accepted,
    Rejected,
    RecipientEnded,
    MailboxFull,
    Unsupported,
    AttachmentLimit,
    Busy,
}
impl Decision {
    pub fn code(self) -> &'static str {
        match self {
            Self::Rejected => "rejected",
            Self::RecipientEnded => "recipient_ended",
            Self::MailboxFull => "mailbox_full",
            Self::Unsupported => "unsupported",
            Self::AttachmentLimit => "attachment_limit",
            Self::Accepted => "accepted",
            Self::Busy => "busy",
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub key: Key,
    pub decision: Decision,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Failed,
    Interrupted,
    Uncertain,
    StaleTurn,
    Undeliverable,
}
impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Uncertain => "uncertain",
            Self::StaleTurn => "stale_turn",
            Self::Undeliverable => "undeliverable",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    pub operation: Option<Id>,
    pub id: Id,
    pub failure: Failure,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "query")]
pub(crate) enum Lookup {
    Collection {
        key: Id,
    },
    Overflow {
        key: Id,
        completed: bool,
        offset: u64,
    },
    Release {
        key: Id,
    },
    Knowledge {
        call: Box<super::knowledge::Call>,
    },
    Operation {
        operation: Box<super::operations::Operation>,
    },
    Result {
        id: Id,
    },
    Output {
        id: Id,
        offset: u64,
        limit: u64,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    rename_all = "snake_case",
    tag = "reply",
    content = "value"
)]
pub(crate) enum Answer {
    Collection {
        key: Id,
        member: Option<Box<crate::runtime::api::joins::JoinMember>>,
    },
    Released {
        key: Id,
    },
    Knowledge(super::knowledge::Outcome),
    Operation(Box<super::operations::Reply>),
    InvalidOffset,
    ArtifactUnavailable,
    ReadFailed,
    Denied,
    Unavailable,
    Expired,
    Result(Observation),
    Output(OutputResponse),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    pub message_id: Id,
    pub recipient: Id,
    pub delivery_state: String,
    pub outcome: CallOutcome,
    pub turn_id: Option<Id>,
    pub output: Option<Content>,
    pub delivery_error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum Content {
    Text { text: String },
    Artifact { artifact: Artifact },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Artifact {
    pub id: Id,
    pub bytes: u64,
}
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Traffic {
    pub receipt: Option<Receipt>,
    pub confirmation: Option<Outcome>,
    pub answer: Option<(u64, Answer)>,
    pub envelope: Option<Envelope>,
    pub outcome: Option<Outcome>,
    pub lookup: Option<(u64, Lookup)>,
}
