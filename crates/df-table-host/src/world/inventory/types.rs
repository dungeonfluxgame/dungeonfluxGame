//! Core standard-inventory domain types, constants, closed key enums, and identifier helpers.

use std::fmt;

use serde::{Deserialize, Serialize};

use df_content::world_bible::is_valid_id;

use super::request::InventoryError;

/// The version of the stored shape, written in every owner file and the index.
pub const SCHEMA: u32 = 1;

/// Maximum number of magic items a creature can be attuned to at once (SRD 5.2.1 p. 221).
pub const MAX_ATTUNEMENT_SLOTS: usize = 3;

/// Maximum total units held of any single uncatalogued item acquired via [`GainSource::Gathered`].
pub const GATHERED_UNCATALOGUED_MAX: u64 = 10;

macro_rules! impl_closed_keys {
    ($ty:ty, $count:expr, [$(($variant:ident, $key:literal)),+ $(,)?]) => {
        impl $ty {
            pub const ALL: [Self; $count] = [$(Self::$variant),+];

            pub fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key),+
                }
            }

            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|variant| variant.key() == key)
            }
        }
    };
}

/// What an owner is. Nothing else differs between a character, a stash, a container and a shop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Character,
    Party,
    Container,
    Shop,
}

impl_closed_keys!(
    OwnerKind,
    4,
    [
        (Character, "character"),
        (Party, "party"),
        (Container, "container"),
        (Shop, "shop"),
    ]
);

impl fmt::Display for OwnerKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// How an item behaves when it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemUse {
    /// Using it uses it up (a supply, a coin spent).
    #[default]
    Consumed,
    /// Using it does not use it up (a tool, a possession); its count falls only when it is lost,
    /// broken, worn out or given away.
    Kept,
}

impl_closed_keys!(ItemUse, 2, [(Consumed, "consumed"), (Kept, "kept")]);

/// One item an owner holds: a stable id, a name, how it looks (its reference sheet in words), how
/// it behaves when used and how many there are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryItem {
    pub id: String,
    pub name: String,
    pub look: String,
    #[serde(default, rename = "use")]
    pub usage: ItemUse,
    pub count: u64,
    /// What one costs in copper pieces when its owner sells it (a trader's ware); none for what is
    /// not for sale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cp: Option<u64>,
    /// The coin one of it is, when the item is money: its value in copper is the coin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coin: Option<df_rules::coins::Denomination>,
}

impl InventoryItem {
    /// Whether it is a ware its owner sells: no coin, and a price above nothing.
    pub fn is_priced_ware(&self) -> bool {
        self.coin.is_none() && self.price_cp.is_some_and(|price| price > 0)
    }
}

/// Everything one owner holds. An item whose count reaches zero stays listed, so its id and words
/// are kept for when it is gained again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub schema: u32,
    pub owner: String,
    pub kind: OwnerKind,
    pub items: Vec<InventoryItem>,
    /// What is put away in a container the owner holds; the rest of each item is carried as it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stowed: Vec<Stowed>,
    /// Held item ids the owner is currently attuned to (at most [`MAX_ATTUNEMENT_SLOTS`], SRD
    /// 5.2.1 p. 221).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attuned: Vec<String>,
    /// Item ids acquired as uncatalogued gathered items that cannot be priced or sold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub non_sellable: Vec<String>,
}

/// `count` of the owner's `item` inside their container `container` (both item ids they hold).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stowed {
    pub item: String,
    pub container: String,
    pub count: u64,
}

/// A change to one item of an owner. `why` is a few words for the history; `Add` of an item the
/// owner does not hold yet needs `name` and `look` (and may say its `use`; an item that is held
/// keeps its own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum InventoryChange {
    /// The owner gains `count` of the item.
    Add {
        item: String,
        count: u64,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        look: Option<String>,
        #[serde(default, rename = "use")]
        usage: Option<ItemUse>,
        /// A new item's price in copper pieces, when it has one.
        #[serde(default)]
        price_cp: Option<u64>,
        #[serde(default)]
        why: String,
    },
    /// `count` of the item leaves the owner (given away, lost, sold, dropped, broken, worn out).
    Remove {
        item: String,
        count: u64,
        #[serde(default)]
        why: String,
    },
    /// `count` of the item is used up. An item whose use is kept cannot be used up.
    Consume {
        item: String,
        count: u64,
        #[serde(default)]
        why: String,
    },
}

impl InventoryChange {
    /// The item the change is to.
    pub fn item(&self) -> &str {
        match self {
            Self::Add { item, .. } | Self::Remove { item, .. } | Self::Consume { item, .. } => item,
        }
    }

    pub(super) fn count(&self) -> u64 {
        match self {
            Self::Add { count, .. } | Self::Remove { count, .. } | Self::Consume { count, .. } => {
                *count
            }
        }
    }

    pub(super) fn why(&self) -> &str {
        match self {
            Self::Add { why, .. } | Self::Remove { why, .. } | Self::Consume { why, .. } => why,
        }
    }

    pub(super) fn kind(&self) -> ChangeKind {
        match self {
            Self::Add { .. } => ChangeKind::Add,
            Self::Remove { .. } => ChangeKind::Remove,
            Self::Consume { .. } => ChangeKind::Consume,
        }
    }
}

/// How an item's count moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Add,
    Remove,
    Consume,
    TransferOut,
    TransferIn,
}

impl_closed_keys!(
    ChangeKind,
    5,
    [
        (Add, "add"),
        (Remove, "remove"),
        (Consume, "consume"),
        (TransferOut, "transfer_out"),
        (TransferIn, "transfer_in"),
    ]
);

/// One change as it was taken: whose item, how, and the count before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryApplied {
    pub owner: String,
    pub item: String,
    pub kind: ChangeKind,
    pub before: u64,
    pub after: u64,
    pub why: String,
}

/// Why a judged line moved an item, a closed list. A gain is `gained` (bought, found, given,
/// received) and nothing else; a loss is any of the others, and each needs what it asks for:
/// `used_up` (spent or applied until gone; never a kept item), `sold` (a gain by exchange in the
/// same line names it as paid), `given_away` (`to` names a character present), or `lost`, `broken`
/// or `worn_out` (`what_happened` says what happened, from what the line shows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryReason {
    Gained,
    UsedUp,
    Sold,
    WornOut,
    Broken,
    Lost,
    GivenAway,
    /// It leaves the owner's hands but stays at the place (thrown, dropped, set down, left
    /// behind): it lies on the place's ground until it is picked up again there.
    Left,
}

impl_closed_keys!(
    InventoryReason,
    8,
    [
        (Gained, "gained"),
        (UsedUp, "used_up"),
        (Sold, "sold"),
        (WornOut, "worn_out"),
        (Broken, "broken"),
        (Lost, "lost"),
        (GivenAway, "given_away"),
        (Left, "left"),
    ]
);

/// Where a gain came from, a closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GainSource {
    /// Something of the owner's went down for it in the same line (`paid_with`).
    Exchange,
    /// Picked up from, or made of, a thing at the place (`where`).
    Found,
    /// Another character present gave it (`from`).
    Given,
    /// Crafted from inputs that are used up in the same line (`made_from`).
    Made,
    /// Picked up freely from the place itself, no thing of it named (dry sticks from a hedgerow, a
    /// stone, water from a stream): something worth nothing, or a catalog or world item worth a
    /// copper at most ([`super::GATHERED_UNIT_CP`]).
    Gathered,
}

impl_closed_keys!(
    GainSource,
    5,
    [
        (Exchange, "exchange"),
        (Found, "found"),
        (Given, "given"),
        (Made, "made"),
        (Gathered, "gathered"),
    ]
);

/// An item and how many of it, in a gain's `paid_with` or `made_from`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemCount {
    pub item: String,
    pub count: u64,
}

/// A model's word on one item a line moves: `change` below zero for what leaves and above for what
/// is gained, the `reason`, and why in a few words. An item not held yet is proposed by a gain
/// with its `name`, `look` and `use`; for one already held they are null. A gain also says its
/// `source`, with the field that source needs: `paid_with` (exchange), `where` (found), `from`
/// (given) or `made_from` (made); the others are empty or null. A loss says its `reason` and what
/// it needs: `to` (given away) or `what_happened` (lost, broken, worn out); a loss with no reason,
/// or one that does not fit the item or lacks what it needs, is refused. Code checks it like any
/// other change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryDelta {
    pub item: String,
    pub change: i64,
    #[serde(default)]
    pub reason: Option<InventoryReason>,
    pub why: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub look: Option<String>,
    #[serde(default, rename = "use")]
    pub usage: Option<ItemUse>,
    #[serde(default)]
    pub source: Option<GainSource>,
    #[serde(default)]
    pub paid_with: Vec<ItemCount>,
    #[serde(default)]
    pub made_from: Vec<ItemCount>,
    #[serde(default, rename = "where")]
    pub place_thing: Option<String>,
    #[serde(default, rename = "from")]
    pub giver: Option<String>,
    #[serde(default)]
    pub what_happened: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// The media library's name of the reference sheet of `item`, held by `owner`.
pub fn sheet_name(owner: &str, item: &str) -> String {
    format!("item-{owner}-{item}.png")
}

/// An id for the log: the id itself when it is one, else `?`, so no free text of the model's gets
/// into a log line.
pub(crate) fn logged_id(text: &str) -> &str {
    if is_valid_id(text) { text } else { "?" }
}

/// `items` as `id*count` joined by `|`.
pub(super) fn logged_counts(items: &[ItemCount]) -> String {
    items
        .iter()
        .map(|named| format!("{}*{}", logged_id(&named.item), named.count))
        .collect::<Vec<_>>()
        .join("|")
}

/// An owner id or item id that is not one: the bible's id grammar.
fn check_id(
    id: &str,
    invalid: impl FnOnce(String) -> InventoryError,
) -> Result<(), InventoryError> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(invalid(id.to_owned()))
    }
}

pub(in crate::world) fn check_owner(owner: &str) -> Result<(), InventoryError> {
    check_id(owner, |owner| InventoryError::InvalidOwner { owner })
}

pub(super) fn check_item_id(item: &str) -> Result<(), InventoryError> {
    check_id(item, |item| InventoryError::InvalidItem { item })
}

pub(super) fn nonblank(text: Option<&String>) -> Option<&str> {
    text.map(|text| text.trim()).filter(|text| !text.is_empty())
}
