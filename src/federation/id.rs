//! The public namespace is independent of provider and SQLite identities.
use super::{Result, invalid};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Kind {
    Agent,
    Message,
    Operation,
    Approval,
    Execution,
    Turn,
    Artifact,
    Comb,
}
impl Kind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Agent => "a",
            Self::Message => "m",
            Self::Operation => "o",
            Self::Approval => "p",
            Self::Execution => "e",
            Self::Turn => "t",
            Self::Artifact => "f",
            Self::Comb => "c",
        }
    }
    pub(crate) fn parse(value: &str) -> Result<Self> {
        [
            Self::Agent,
            Self::Message,
            Self::Operation,
            Self::Approval,
            Self::Execution,
            Self::Turn,
            Self::Artifact,
            Self::Comb,
        ]
        .into_iter()
        .find(|kind| kind.code() == value)
        .ok_or_else(invalid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Id {
    pub(crate) federation: String,
    pub(crate) issuer: i64,
    pub(crate) kind: Kind,
    pub(crate) serial: i64,
}
pub(super) fn valid_network(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn number(value: &str) -> Result<i64> {
    if !matches!(value.as_bytes().first(), Some(b'1'..=b'9')) {
        return Err(invalid());
    }
    value.parse().map_err(|e| invalid().with_source(e))
}
impl FromStr for Id {
    type Err = crate::error::Error;
    fn from_str(value: &str) -> Result<Self> {
        if value.len() > 78 {
            return Err(invalid());
        }
        let mut fields = value.split('.');
        if fields.next() != Some("dh1") {
            return Err(invalid());
        }
        let federation = fields
            .next()
            .filter(|v| valid_network(v))
            .ok_or_else(invalid)?
            .to_owned();
        let issuer = number(fields.next().ok_or_else(invalid)?)?;
        let kind = Kind::parse(fields.next().ok_or_else(invalid)?)?;
        let serial = number(fields.next().ok_or_else(invalid)?)?;
        if !valid_slot(issuer) || fields.next().is_some() {
            return Err(invalid());
        }
        Ok(Self {
            federation,
            issuer,
            kind,
            serial,
        })
    }
}
impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "dh1.{}.{}.{}.{}",
            self.federation,
            self.issuer,
            self.kind.code(),
            self.serial
        )
    }
}
impl TryFrom<String> for Id {
    type Error = crate::error::Error;
    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}
impl From<Id> for String {
    fn from(value: Id) -> Self {
        value.to_string()
    }
}
pub(crate) fn agent_label(s: &str) -> &str {
    if s.parse::<Id>().is_ok_and(|id| id.kind == Kind::Agent) {
        return s.splitn(3, '.').nth(2).unwrap_or(s);
    }
    s.get(..8).unwrap_or(s)
}
pub(crate) fn is_agent(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok() || s.parse::<Id>().is_ok_and(|id| id.kind == Kind::Agent)
}
pub(crate) const fn valid_slot(slot: i64) -> bool {
    slot > 0 && slot <= 96
}
pub(crate) fn canonical_uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}
pub(crate) fn qualified(s: &str, kind: Kind) -> bool {
    if s.parse::<Id>().is_ok_and(|v| v.kind == kind) {
        return true;
    }
    qualified_local(s, kind.code())
}
pub(crate) fn join(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    if canonical_uuid(s) || qualified_local(s, "j") {
        Ok(s.to_owned())
    } else {
        Err(hive_input::validate::Violation::invalid(
            "a join ID returned by batch --join on this installation",
        ))
    }
}
fn qualified_local(s: &str, kind: &str) -> bool {
    let mut fields = s.split('.');
    fields.next() == Some("local")
        && fields.next().is_some_and(valid_network)
        && fields
            .next()
            .is_some_and(|n| number(n).is_ok_and(valid_slot))
        && fields.next() == Some(kind)
        && fields.next().is_some_and(canonical_uuid)
        && fields.next().is_none()
}
fn offline_id(
    s: &str,
    kind: Kind,
    expected: &'static str,
) -> std::result::Result<String, hive_input::validate::Violation> {
    if s.parse::<Id>().is_ok_and(|id| id.kind == kind) {
        Ok(s.to_owned())
    } else {
        Err(hive_input::validate::Violation::invalid(expected))
    }
}
pub(super) fn message(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    offline_id(
        s,
        Kind::Message,
        "the qualified dh1 message ID of a pending send",
    )
}
pub(super) fn comb(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    offline_id(
        s,
        Kind::Comb,
        "the qualified dh1 Comb ID from federation export-comb",
    )
}
pub(crate) fn valid_alias(s: &str) -> bool {
    (1..=63).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
pub(crate) fn alias(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    if valid_alias(s) {
        Ok(s.to_owned())
    } else {
        Err(hive_input::validate::Violation::invalid(
            "a node alias of 1 to 63 ASCII letters, digits or hyphens",
        ))
    }
}
pub(crate) fn approval(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    if qualified(s, Kind::Approval) {
        return Ok(s.into());
    }
    hive_input::clap::parsers::uuid(s)
        .map_err(|e| e.with_expected("a UUID or a dh1/local approval ID copied unchanged"))
}
pub(crate) fn artifact(s: &str) -> std::result::Result<String, hive_input::validate::Violation> {
    if qualified(s, Kind::Artifact) {
        return Ok(s.into());
    }
    hive_input::clap::parsers::uuid(s)
        .map_err(|e| e.with_expected("a UUID or a dh1/local artifact ID copied unchanged"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_canonical_spelling() {
        let fed = "0723bf3207f7441582cdbb7dcf848cd4";
        for bad in [
            "0.a.1",
            "97.a.1",
            "01.a.1",
            "+1.a.1",
            "1.a.-2",
            "1.a.01",
            "1.m.0",
            "1.x.1",
            "3.a.4.",
            "3.a.9223372036854775808",
        ] {
            assert!(format!("dh1.{fed}.{bad}").parse::<Id>().is_err());
        }
        let max = format!("dh1.{fed}.96.t.{}", i64::MAX);
        assert_eq!(max.len(), 61);
        assert_eq!(max.parse::<Id>().unwrap().to_string(), max);
        assert!(max.to_uppercase().parse::<Id>().is_err());
        assert!(uuid::Uuid::new_v4().to_string().parse::<Id>().is_err());
    }
}
