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
        if fields.next().is_some() {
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_canonical_spelling() {
        let fed = "0723bf3207f7441582cdbb7dcf848cd4";
        for bad in [
            "0.a.1",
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
        let max = format!("dh1.{fed}.{}.t.{}", i64::MAX, i64::MAX);
        assert_eq!(max.len(), 78);
        assert_eq!(max.parse::<Id>().unwrap().to_string(), max);
        assert!(max.to_uppercase().parse::<Id>().is_err());
        assert!(uuid::Uuid::new_v4().to_string().parse::<Id>().is_err());
    }
}
