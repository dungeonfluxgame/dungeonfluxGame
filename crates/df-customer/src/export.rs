//! The complete copy of an account's data (launch plan 13.11): the typed sections a caller composes
//! from its ports, and the rules that keep a copy honest. A section is a struct with fixed fields,
//! so a caller cannot add a key, overwrite the account's own record or smuggle in anything the
//! type does not name; `ExportSections::validate` refuses what is malformed before any of it is
//! written into a copy.

use serde_json::{Value, json};

use crate::access::Authenticated;

/// The most records one section may carry; a copy past it is refused rather than cut short.
pub const MAXIMUM_SECTION_RECORDS: usize = 200_000;
/// The longest text one record may carry, in bytes.
pub const MAXIMUM_RECORD_TEXT_BYTES: usize = 1024 * 1024;

/// A character template the person owns. `details` is the template's own stored data, not a label
/// made up from its id: an adapter that cannot supply it must refuse the section instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCharacter {
    pub template_id: String,
    pub name: String,
    pub summary: String,
    pub details: String,
}

/// One entry of a campaign's record that the person's own audience may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportExcerptEntry {
    pub entry_id: String,
    pub at_ms: u64,
    pub text: String,
}

/// What the person may take from one campaign they belong to: their role and the entries their own
/// audience may read. Never other people's private notes, hidden game-master state, credentials or
/// operator material: the adapter reads only what that audience is allowed to see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCampaignExcerpt {
    pub campaign_id: String,
    pub campaign_name: String,
    pub role: String,
    pub entries: Vec<ExportExcerptEntry>,
}

/// Which way money went on a usage line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportDirection {
    Charge,
    Credit,
}

/// One line of the person's own usage statement, with the exact underlying units (the plan:
/// screens show cents, detailed exports keep exact micro-dollars) and the cents shown on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportUsageLine {
    /// The statement line's own id: the reference to quote when asking about this line.
    pub reference: String,
    pub at_ms: u64,
    pub what: String,
    pub campaign: Option<String>,
    pub direction: ExportDirection,
    pub amount_micro_dollars: u64,
    /// What the statement screen shows for the same line (a charge rounded up, a credit down).
    pub amount_usd_shown: String,
    /// What was used (seconds of table time, tenths of an audio minute, a count of pictures), when
    /// the line has a quantity.
    pub quantity: Option<ExportQuantity>,
    pub status: String,
}

/// A quantity on a usage line, in the unit the statement keeps it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportQuantity {
    /// `seconds`, `audio_tenths_of_minute` or `images`.
    pub unit: String,
    /// How many of that unit were used.
    pub amount: u64,
}

/// A file the person uploaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportUpload {
    pub upload_id: String,
    pub kind: String,
    pub uploaded_at_ms: u64,
    pub size_bytes: u64,
}

/// Media the service generated for the person's tables. Not an upload, so it has its own key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportGeneratedMedia {
    pub asset_id: String,
    pub kind: String,
    pub campaign: Option<String>,
    pub created_at_ms: u64,
    pub size_bytes: u64,
}

/// Every section a complete copy carries beyond the account's own record. All of them are
/// required: an empty list says there is nothing, while a source that cannot be read refuses the
/// whole copy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportSections {
    pub character_templates: Vec<ExportCharacter>,
    pub campaign_excerpts: Vec<ExportCampaignExcerpt>,
    pub usage_statements: Vec<ExportUsageLine>,
    pub uploads: Vec<ExportUpload>,
    pub generated_media: Vec<ExportGeneratedMedia>,
}

/// What one page of a section may hold. A port returns records in a stable order from `cursor`
/// and stops at the first of two bounds: `limit` records, or the record that takes the page's
/// estimated bytes (`estimated_bytes` of each, summed) to `max_bytes` or past it. It always returns
/// at least one record when any is left, so a single oversized record is seen by the caller and
/// refused there rather than skipped. A port must stop reading at the bound, never read a whole
/// section and cut it afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportPageRequest<'a> {
    /// Where the previous page ended (`ExportPage::next_cursor`); `None` for the first page.
    pub cursor: Option<&'a str>,
    /// The most records the page may hold.
    pub limit: usize,
    /// The estimated bytes at which the page stops: the room the copy has left.
    pub max_bytes: usize,
}

/// One page of a section, read from a port that bounds what it returns (see `ExportPageRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPage<T> {
    /// The records of this page, in the section's stable order. Never more than the request's
    /// `limit`.
    pub records: Vec<T>,
    /// The cursor to pass for the next page; `None` on the last page.
    pub next_cursor: Option<String>,
}

/// A record as it is written in the copy: compact JSON text. Our own type, so no JSON library's
/// type crosses the crate boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportJson(String);

impl ExportJson {
    /// The record's compact JSON text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a set of sections was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionError {
    /// The copy would be larger than `MAXIMUM_EXPORT_BYTES`.
    TooLarge,
    /// A record has no id (or a repeated one) or a name that is empty.
    BadRecord,
    /// A section has more records than a copy may carry.
    TooMany,
    /// A record's text is longer than a copy may carry.
    TooLong,
}

fn unique(ids: impl Iterator<Item = String>) -> bool {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter().all(|id| !id.is_empty() && seen.insert(id))
}

/// The bytes `value` takes in a compact copy, escaping included, and the comma after it. Counted
/// as it is written, so nothing is held.
fn serialized_bytes(value: &Value) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buffer.len());
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    // Writing to a counter cannot fail; a value that somehow did would count as what it wrote.
    let _ = serde_json::to_writer(&mut counter, value);
    counter.0.saturating_add(1)
}

impl ExportCharacter {
    /// The record as it appears in the copy, as a value.
    pub(crate) fn value(&self) -> Value {
        json!({
            "template_id": self.template_id,
            "name": self.name,
            "summary": self.summary,
            "details": self.details,
        })
    }

    /// The record as it is written in the copy.
    pub fn to_json(&self) -> ExportJson {
        ExportJson(self.value().to_string())
    }

    /// The bytes this record takes in the compact copy: its real serialized size, with every
    /// escape (a newline or quote in a text takes two bytes) and separator counted.
    pub fn estimated_bytes(&self) -> usize {
        serialized_bytes(&self.value())
    }
}

impl ExportExcerptEntry {
    fn value(&self) -> Value {
        json!({
            "entry_id": self.entry_id,
            "at_ms": self.at_ms,
            "text": self.text,
        })
    }
}

impl ExportCampaignExcerpt {
    /// The record as it appears in the copy, as a value.
    pub(crate) fn value(&self) -> Value {
        json!({
            "campaign_id": self.campaign_id,
            "campaign_name": self.campaign_name,
            "role": self.role,
            "entries": self.entries.iter().map(ExportExcerptEntry::value).collect::<Vec<_>>(),
        })
    }

    /// The record as it is written in the copy.
    pub fn to_json(&self) -> ExportJson {
        ExportJson(self.value().to_string())
    }

    /// The bytes this record takes in the compact copy, entries included (see
    /// `ExportCharacter::estimated_bytes`).
    pub fn estimated_bytes(&self) -> usize {
        serialized_bytes(&self.value())
    }
}

impl ExportUsageLine {
    /// The record as it appears in the copy, as a value.
    pub(crate) fn value(&self) -> Value {
        json!({
            "reference": self.reference,
            "at_ms": self.at_ms,
            "what": self.what,
            "campaign": self.campaign,
            "direction": match self.direction {
                ExportDirection::Charge => "charge",
                ExportDirection::Credit => "credit",
            },
            "amount_micro_dollars": self.amount_micro_dollars,
            "amount_usd_shown": self.amount_usd_shown,
            "quantity": self.quantity.as_ref().map(|quantity| json!({
                "unit": quantity.unit,
                "amount": quantity.amount,
            })),
            "status": self.status,
        })
    }

    /// The record as it is written in the copy.
    pub fn to_json(&self) -> ExportJson {
        ExportJson(self.value().to_string())
    }

    /// The bytes this record takes in the compact copy (see `ExportCharacter::estimated_bytes`).
    pub fn estimated_bytes(&self) -> usize {
        serialized_bytes(&self.value())
    }
}

impl ExportUpload {
    /// The record as it appears in the copy, as a value.
    pub(crate) fn value(&self) -> Value {
        json!({
            "upload_id": self.upload_id,
            "kind": self.kind,
            "uploaded_at_ms": self.uploaded_at_ms,
            "size_bytes": self.size_bytes,
        })
    }

    /// The record as it is written in the copy.
    pub fn to_json(&self) -> ExportJson {
        ExportJson(self.value().to_string())
    }

    /// The bytes this record takes in the compact copy (see `ExportCharacter::estimated_bytes`).
    pub fn estimated_bytes(&self) -> usize {
        serialized_bytes(&self.value())
    }
}

impl ExportGeneratedMedia {
    /// The record as it appears in the copy, as a value.
    pub(crate) fn value(&self) -> Value {
        json!({
            "asset_id": self.asset_id,
            "kind": self.kind,
            "campaign": self.campaign,
            "created_at_ms": self.created_at_ms,
            "size_bytes": self.size_bytes,
        })
    }

    /// The record as it is written in the copy.
    pub fn to_json(&self) -> ExportJson {
        ExportJson(self.value().to_string())
    }

    /// The bytes this record takes in the compact copy (see `ExportCharacter::estimated_bytes`).
    pub fn estimated_bytes(&self) -> usize {
        serialized_bytes(&self.value())
    }
}

/// The room left in a copy while its sections are collected. A caller takes each record's
/// estimated size as it adds the record, and stops with `SectionError::TooLarge` the moment the
/// copy could no longer fit, before collecting the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportBudget {
    remaining: usize,
}

impl ExportBudget {
    /// The room left, in estimated bytes.
    pub fn remaining(&self) -> usize {
        self.remaining
    }

    /// A budget of the whole copy: `MAXIMUM_EXPORT_BYTES`, less room for the account's own record.
    pub fn new() -> Self {
        Self {
            remaining: crate::lifecycle::MAXIMUM_EXPORT_BYTES.saturating_sub(64 * 1024),
        }
    }

    /// Takes `bytes` from the budget; refuses, and takes nothing, when they do not fit.
    pub fn take(&mut self, bytes: usize) -> Result<(), SectionError> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(SectionError::TooLarge)?;
        Ok(())
    }
}

impl Default for ExportBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl ExportSections {
    /// About how many bytes the sections take in the copy, summed without building it.
    pub fn estimated_bytes(&self) -> usize {
        self.character_templates
            .iter()
            .map(ExportCharacter::estimated_bytes)
            .chain(
                self.campaign_excerpts
                    .iter()
                    .map(ExportCampaignExcerpt::estimated_bytes),
            )
            .chain(
                self.usage_statements
                    .iter()
                    .map(ExportUsageLine::estimated_bytes),
            )
            .chain(self.uploads.iter().map(ExportUpload::estimated_bytes))
            .chain(
                self.generated_media
                    .iter()
                    .map(ExportGeneratedMedia::estimated_bytes),
            )
            .sum()
    }

    /// Refuses malformed sections: empty or repeated ids, oversized sections or texts, and sections
    /// that cannot fit in a copy.
    pub fn validate(&self) -> Result<(), SectionError> {
        let mut budget = ExportBudget::new();
        budget.take(self.estimated_bytes())?;
        let counts = [
            self.character_templates.len(),
            self.campaign_excerpts.len(),
            self.usage_statements.len(),
            self.uploads.len(),
            self.generated_media.len(),
        ];
        if counts.iter().any(|count| *count > MAXIMUM_SECTION_RECORDS) {
            return Err(SectionError::TooMany);
        }
        let ids_ok = unique(
            self.character_templates
                .iter()
                .map(|c| c.template_id.clone()),
        ) && unique(self.campaign_excerpts.iter().map(|c| c.campaign_id.clone()))
            && unique(self.uploads.iter().map(|u| u.upload_id.clone()))
            && unique(
                self.usage_statements
                    .iter()
                    .map(|line| line.reference.clone()),
            )
            && unique(self.generated_media.iter().map(|m| m.asset_id.clone()))
            && self.campaign_excerpts.iter().all(|campaign| {
                unique(campaign.entries.iter().map(|entry| entry.entry_id.clone()))
            });
        if !ids_ok || self.character_templates.iter().any(|c| c.name.is_empty()) {
            return Err(SectionError::BadRecord);
        }
        let longest = self
            .character_templates
            .iter()
            .flat_map(|c| [c.summary.len(), c.details.len()])
            .chain(
                self.campaign_excerpts
                    .iter()
                    .flat_map(|c| c.entries.iter().map(|entry| entry.text.len())),
            )
            .max()
            .unwrap_or(0);
        if longest > MAXIMUM_RECORD_TEXT_BYTES {
            return Err(SectionError::TooLong);
        }
        Ok(())
    }

    /// The sections as the fixed keys of a copy. Only these keys exist, so nothing here can
    /// overwrite the account's own record.
    pub(crate) fn into_json(self) -> [(&'static str, Value); 5] {
        [
            (
                "character_templates",
                self.character_templates
                    .iter()
                    .map(ExportCharacter::value)
                    .collect(),
            ),
            (
                "campaign_excerpts",
                self.campaign_excerpts
                    .iter()
                    .map(ExportCampaignExcerpt::value)
                    .collect(),
            ),
            (
                "usage_statements",
                self.usage_statements
                    .iter()
                    .map(ExportUsageLine::value)
                    .collect(),
            ),
            (
                "uploads",
                self.uploads.iter().map(ExportUpload::value).collect(),
            ),
            (
                "generated_media",
                self.generated_media
                    .iter()
                    .map(ExportGeneratedMedia::value)
                    .collect(),
            ),
        ]
    }
}

/// How many data actions (export requests and downloads) an account may take in a window, as the
/// service's throttle policy sets it. The port that records exports spends against it atomically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataQuota {
    /// The most data actions the account may take in one window.
    pub limit: u32,
    /// How long a data action counts against the limit, in milliseconds.
    pub window_ms: u64,
}

/// Proof that one account's person has just proved who they are for a data export, under the
/// password-attempt limit. It is neither `Copy` nor `Clone`, holds the account it was made for and
/// a nonce, and only `CustomerService::verify_data_proof` makes one; `export_with_sections`
/// consumes it and exports that account and no other.
pub struct VerifiedDataProof {
    pub(crate) caller: Box<Authenticated>,
    pub(crate) nonce: u64,
}

impl std::fmt::Debug for VerifiedDataProof {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedDataProof")
            .field("nonce", &self.nonce)
            .finish_non_exhaustive()
    }
}

impl VerifiedDataProof {
    /// The account the person proved themselves for.
    pub fn account_id(&self) -> df_types::AccountId {
        self.caller.account.id
    }

    /// A number unique to this proof, for the audit line.
    pub fn nonce(&self) -> u64 {
        self.nonce
    }
}

/// The answer to proving who the person is before a data action.
#[derive(Debug)]
pub enum DataProofResult {
    /// Proved: the one-use token for this account.
    Verified(VerifiedDataProof),
    /// The password was wrong, or the sign-in is not recent enough.
    NotReauthenticated,
    /// Too many password attempts; nothing was verified.
    Throttled,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(id: &str) -> ExportCharacter {
        ExportCharacter {
            template_id: id.to_owned(),
            name: "Vell".to_owned(),
            summary: String::new(),
            details: String::new(),
        }
    }

    #[test]
    fn empty_sections_are_valid_because_empty_is_a_real_answer() {
        assert_eq!(ExportSections::default().validate(), Ok(()));
    }

    #[test]
    fn a_record_with_no_id_or_a_repeated_one_is_refused() {
        let with = |characters| ExportSections {
            character_templates: characters,
            ..ExportSections::default()
        };
        assert_eq!(
            with(vec![character("")]).validate(),
            Err(SectionError::BadRecord)
        );
        assert_eq!(
            with(vec![character("a"), character("a")]).validate(),
            Err(SectionError::BadRecord)
        );
        assert_eq!(
            with(vec![character("a"), character("b")]).validate(),
            Ok(())
        );
    }

    #[test]
    fn an_oversized_text_is_refused_instead_of_cut() {
        let long = ExportCharacter {
            details: "x".repeat(MAXIMUM_RECORD_TEXT_BYTES + 1),
            ..character("a")
        };
        let sections = ExportSections {
            character_templates: vec![long],
            ..ExportSections::default()
        };
        assert_eq!(sections.validate(), Err(SectionError::TooLong));
    }

    #[test]
    fn the_budget_refuses_a_record_that_would_not_fit_and_takes_nothing_for_it() {
        let mut budget = ExportBudget::new();
        assert_eq!(
            budget.take(crate::lifecycle::MAXIMUM_EXPORT_BYTES),
            Err(SectionError::TooLarge)
        );
        assert_eq!(budget.take(1_000), Ok(()));
        let big = ExportCharacter {
            details: "x".repeat(crate::lifecycle::MAXIMUM_EXPORT_BYTES),
            ..character("a")
        };
        let sections = ExportSections {
            character_templates: vec![big],
            ..ExportSections::default()
        };
        assert_eq!(sections.validate(), Err(SectionError::TooLarge));
    }

    #[test]
    fn a_record_costs_its_real_serialized_size_with_every_escape_counted() {
        let plain = ExportCharacter {
            details: "x".repeat(1_000),
            ..character("a")
        };
        let escaped = ExportCharacter {
            details: "\n".repeat(1_000),
            ..character("a")
        };
        // A newline is two bytes in JSON: the text length alone would undercount by half.
        assert_eq!(escaped.estimated_bytes(), plain.estimated_bytes() + 1_000);
        assert_eq!(
            escaped.estimated_bytes(),
            escaped.to_json().as_str().len() + 1
        );
    }

    #[test]
    fn the_sections_are_written_under_their_fixed_keys_only() {
        let keys: Vec<&str> = ExportSections::default()
            .into_json()
            .iter()
            .map(|(key, _)| *key)
            .collect();
        assert_eq!(keys, crate::EXPORT_SECTIONS.to_vec());
    }
}
