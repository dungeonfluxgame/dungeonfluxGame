//! Error contract for the seat pages read and action routes (`PagesError`).

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use df_playground::pages::wire::PagesErrorKind;

use crate::dev_http::RouteError;
use crate::seat::request::SeatError;
use crate::world::memory::MemoryError;

/// Why a seat pages route refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum PagesError {
    Memory {
        cause: MemoryError,
    },
    /// The story has no line of this number.
    UnknownLine {
        line: u64,
    },
    /// The shared screen shows no picture to snap.
    NothingShown,
    /// The bag holds none of `item`.
    NotCarried {
        item: String,
    },
    /// `item` has no price to sell it for.
    NoPrice {
        item: String,
    },
    /// `to` carries no coin to pay with.
    NoCoin {
        to: String,
    },
    /// `to`'s coins cannot make the price exactly (no change is given).
    NoExactCoin {
        to: String,
    },
    /// Terms with `to` are open already: they answer those first.
    OfferOpen {
        to: String,
    },
    /// The terms cannot be offered; `detail` says why (`world::deal_miss`).
    OfferRefused {
        detail: String,
    },
    /// The inventory did not take the change.
    Inventory {
        cause: crate::world::InventoryError,
    },
    /// The seat, its key or its hero refused, in the seat routes' own shape (`{"error":
    /// "unknown_key"}`), so a phone reads a lost key alike on every route.
    #[serde(untagged)]
    Seat(SeatError),
}

impl std::fmt::Display for PagesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Seat(cause) => cause.fmt(formatter),
            Self::Memory { cause } => cause.fmt(formatter),
            Self::UnknownLine { line } => write!(formatter, "the story has no line {line}"),
            Self::NothingShown => formatter.write_str("the main screen shows no picture to snap"),
            Self::NotCarried { item } => write!(formatter, "the bag holds no {item}"),
            Self::NoPrice { item } => write!(formatter, "{item} has no price to sell it for"),
            Self::NoCoin { to } => write!(formatter, "{to} carries no coin to pay with"),
            Self::NoExactCoin { to } => {
                write!(formatter, "{to}'s coins cannot make the price exactly")
            }
            Self::OfferOpen { to } => write!(formatter, "terms with {to} are open already"),
            Self::OfferRefused { detail } => {
                write!(formatter, "the terms cannot be offered: {detail}")
            }
            Self::Inventory { cause } => cause.fmt(formatter),
        }
    }
}

impl PagesError {
    /// The refusal as the phone reads it: one of the shared `PagesErrorKind`s.
    pub fn kind(&self) -> PagesErrorKind {
        match self {
            Self::Memory { .. } => PagesErrorKind::Memory,
            Self::UnknownLine { .. } => PagesErrorKind::UnknownLine,
            Self::NothingShown => PagesErrorKind::NothingShown,
            Self::NotCarried { .. } => PagesErrorKind::NotCarried,
            Self::NoPrice { .. } => PagesErrorKind::NoPrice,
            Self::NoCoin { .. } => PagesErrorKind::NoCoin,
            Self::NoExactCoin { .. } => PagesErrorKind::NoExactCoin,
            Self::OfferOpen { .. } => PagesErrorKind::OfferOpen,
            Self::OfferRefused { .. } => PagesErrorKind::OfferRefused,
            Self::Inventory { cause } => cause.pages_kind(),
            Self::Seat(cause) => PagesErrorKind::Seat(cause.kind()),
        }
    }

    pub(crate) fn error_key(&self) -> &'static str {
        match self {
            Self::Memory { cause } => cause.key(),
            other => other.kind().key(),
        }
    }
}

impl std::error::Error for PagesError {}

impl RouteError for PagesError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Seat(cause) => cause.status(),
            Self::Memory { cause } => cause.status(),
            Self::UnknownLine { .. } | Self::NotCarried { .. } => StatusCode::NOT_FOUND,
            Self::NothingShown
            | Self::NoPrice { .. }
            | Self::NoCoin { .. }
            | Self::NoExactCoin { .. }
            | Self::OfferOpen { .. }
            | Self::OfferRefused { .. } => StatusCode::CONFLICT,
            Self::Inventory { cause } => cause.status(),
        }
    }
}

impl From<SeatError> for PagesError {
    fn from(cause: SeatError) -> Self {
        Self::Seat(cause)
    }
}

impl From<MemoryError> for PagesError {
    fn from(cause: MemoryError) -> Self {
        Self::Memory { cause }
    }
}
