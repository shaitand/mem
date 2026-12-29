// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Ids of every stored thing (SPEC.md sections 4, 5.1, 5.8, 21 and 30.1).
//!
//! A numbered id is a whole number given by the store (`Store::next_id`),
//! starting at 1 and never reused. Number 0 of the node ids is the pruning
//! node. Ids that come from outside the program (the harness's session id,
//! the client's request id, the id of a meaning component) are text.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

macro_rules! numbered_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            /// The number inside the id.
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl From<u64> for $name {
            fn from(n: u64) -> Self {
                Self(n)
            }
        }
    };
}

macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// The text of the id.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

numbered_id!(
    /// A node: an element (all its versions), a trigger, a situation, or the
    /// pruning node (section 5.1). Relationship vectors are keyed by it. One
    /// number space serves every kind of node, so "in order of node id"
    /// (section 20.1) is one total order.
    NodeId
);

/// The one pruning node (section 5.1). It has no text and no meaning and is
/// never in a context.
pub const PRUNING_NODE: NodeId = NodeId(0);

numbered_id!(
    /// One version of an element (`id` of section 5.2). The element across
    /// its versions is its [`NodeId`].
    ElementId
);
numbered_id!(
    /// A reference chunk (sections 5.6 and 18).
    ChunkId
);
numbered_id!(
    /// An indexed document (sections 5.6 and 18).
    DocId
);
numbered_id!(
    /// The number of a turn, given across the whole store in the order turns
    /// open (section 4).
    TurnNo
);
numbered_id!(
    /// The number of a round, given across the whole store in the order
    /// rounds close (section 4). `now` is a `RoundNo`: `rounds_closed + 1`.
    RoundNo
);
numbered_id!(
    /// The identity of a round record. A round has no [`RoundNo`] until it
    /// closes, so the record is keyed by this id (section 5.8).
    RoundId
);
numbered_id!(
    /// A point: a moment at which the offered list was computed (sections 4
    /// and 9.4). The client confirms it with `shown <point id>`.
    PointId
);
numbered_id!(
    /// One occasion record (sections 4 and 21).
    OccasionId
);
numbered_id!(
    /// A scope (section 31.1). The root is [`ScopeId::ROOT`].
    ScopeId
);

impl ScopeId {
    /// The root: the one scope every store has, an ancestor of every
    /// other.
    pub const ROOT: ScopeId = ScopeId(0);

    /// Whether this is the root.
    pub fn is_root(&self) -> bool {
        *self == ScopeId::ROOT
    }
}
numbered_id!(
    /// An idle pass (sections 5.8 and 17).
    PassId
);
numbered_id!(
    /// One exposure record (section 21).
    ExposureId
);
numbered_id!(
    /// One entry of the command log (section 21).
    CommandId
);

text_id!(
    /// A session: one run of a harness. The id is the harness's own
    /// (section 30.2).
    SessionId
);
text_id!(
    /// The id a client gives a request so that it is done once (section 22.1,
    /// rule 4).
    RequestId
);
text_id!(
    /// The id of a meaning component (section 6.1): the hash of the built-in
    /// table, or the address, model name and vector length of a configured
    /// server.
    ComponentId
);

/// An id as the model or a client writes it in a command (section 30.1,
/// `unknown_id`: an element, a chunk, a point or a pass).
///
/// The text form is one lower-case letter and the number: `e12` an element
/// version, `c12` a chunk, `p12` a point, `i12` an idle pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum IdRef {
    /// A version of an element.
    Element(ElementId),
    /// A reference chunk.
    Chunk(ChunkId),
    /// A point.
    Point(PointId),
    /// An idle pass.
    Pass(PassId),
    /// A turn, written `t` and its number: a source of an element written
    /// from an episode (section 32.2).
    Turn(TurnNo),
}

impl fmt::Display for IdRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdRef::Element(id) => write!(f, "e{}", id.0),
            IdRef::Chunk(id) => write!(f, "c{}", id.0),
            IdRef::Point(id) => write!(f, "p{}", id.0),
            IdRef::Pass(id) => write!(f, "i{}", id.0),
            IdRef::Turn(id) => write!(f, "t{}", id.0),
        }
    }
}

/// A text that is not an id in the form [`IdRef`] writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdParseError(pub String);

impl fmt::Display for IdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not an id: {:?}", self.0)
    }
}

impl std::error::Error for IdParseError {}

impl FromStr for IdRef {
    type Err = IdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || IdParseError(s.to_owned());
        let mut chars = s.chars();
        let letter = chars.next().ok_or_else(bad)?;
        let digits = chars.as_str();
        // Only plain digits: `u64::from_str` alone would also take a sign.
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let n: u64 = digits.parse().map_err(|_| bad())?;
        match letter {
            'e' => Ok(IdRef::Element(ElementId(n))),
            'c' => Ok(IdRef::Chunk(ChunkId(n))),
            'p' => Ok(IdRef::Point(PointId(n))),
            'i' => Ok(IdRef::Pass(PassId(n))),
            't' => Ok(IdRef::Turn(TurnNo(n))),
            _ => Err(bad()),
        }
    }
}

impl From<IdRef> for String {
    fn from(id: IdRef) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for IdRef {
    type Error = IdParseError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

macro_rules! display_as_idref {
    ($name:ident, $variant:ident) => {
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                IdRef::$variant(*self).fmt(f)
            }
        }
    };
}

display_as_idref!(ElementId, Element);
display_as_idref!(ChunkId, Chunk);
display_as_idref!(PointId, Point);
display_as_idref!(PassId, Pass);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r30_1_id_text_reads_back_as_the_same_id() {
        for id in [
            IdRef::Element(ElementId(1)),
            IdRef::Chunk(ChunkId(42)),
            IdRef::Point(PointId(u64::MAX)),
            IdRef::Pass(PassId(7)),
        ] {
            let text = id.to_string();
            assert_eq!(text.parse::<IdRef>(), Ok(id), "{text}");
        }
        assert_eq!(ElementId(12).to_string(), "e12");
        assert_eq!(ChunkId(3).to_string(), "c3");
    }

    #[test]
    fn r30_1_text_that_is_not_an_id_is_refused_not_guessed() {
        for bad in [
            "",
            "e",
            "12",
            "x12",
            "e-1",
            "e+1",
            "e1.5",
            "e 1",
            "E1",
            "e99999999999999999999999",
            "é1",
        ] {
            assert!(bad.parse::<IdRef>().is_err(), "{bad:?} was taken as an id");
        }
    }

    #[test]
    fn r5_1_pruning_node_is_one_fixed_id_below_every_given_id() {
        assert_eq!(PRUNING_NODE, NodeId(0));
        assert!(PRUNING_NODE < NodeId(1));
    }
}
