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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportCharacter {
    pub template_id: String,
    pub name: String,
    pub summary: String,
    pub details: String,
}

/// One entry of a campaign's record that the person's own audience may read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportExcerptEntry {
    pub entry_id: String,
    pub at_ms: u64,
    pub text: String,
}

/// What the person may take from one campaign they belong to: their role and the entries their own
/// audience may read. Never other people's private notes, hidden game-master state, credentials or
/// operator material: the adapter reads only what that audience is allowed to see.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportCampaignExcerpt {
    pub campaign_id: String,
    pub campaign_name: String,
    pub role: String,
    pub entries: Vec<ExportExcerptEntry>,
}

/// Which way money went on a usage line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExportDirection {
    Charge,
    Credit,
}

/// One line of the person's own usage statement, with the exact underlying units (the plan:
/// screens show cents, detailed exports keep exact micro-dollars) and the cents shown on screen.
#[derive(Clone, Debug, Eq, PartialEq)]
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportQuantity {
    /// `seconds`, `audio_tenths_of_minute` or `images`.
    pub unit: String,
    /// How many of that unit were used.
    pub amount: u64,
}

/// A file the person uploaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportUpload {
    pub upload_id: String,
    pub kind: String,
    pub uploaded_at_ms: u64,
    pub size_bytes: u64,
}

/// Media the service generated for the person's tables. Not an upload, so it has its own key.
#[derive(Clone, Debug, Eq, PartialEq)]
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
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExportSections {
    pub character_templates: Vec<ExportCharacter>,
    pub campaign_excerpts: Vec<ExportCampaignExcerpt>,
    pub usage_statements: Vec<ExportUsageLine>,
    pub uploads: Vec<ExportUpload>,
    pub generated_media: Vec<ExportGeneratedMedia>,
}

/// Bytes a record costs in the copy beyond its text: keys, quotes, separators.
const RECORD_OVERHEAD_BYTES: usize = 96;

/// Why a set of sections was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

impl ExportCharacter {
    /// About how many bytes this record takes in the copy (its text plus keys and separators).
    pub fn estimated_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES
            + self.template_id.len()
            + self.name.len()
            + self.summary.len()
            + self.details.len()
    }
}

impl ExportCampaignExcerpt {
    /// About how many bytes this record takes in the copy.
    pub fn estimated_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES
            + self.campaign_id.len()
            + self.campaign_name.len()
            + self.role.len()
            + self
                .entries
                .iter()
                .map(|entry| RECORD_OVERHEAD_BYTES + entry.entry_id.len() + entry.text.len())
                .sum::<usize>()
    }
}

impl ExportUsageLine {
    /// About how many bytes this record takes in the copy.
    pub fn estimated_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES
            + self.reference.len()
            + self.what.len()
            + self.campaign.as_ref().map_or(0, String::len)
            + self.amount_usd_shown.len()
            + self.status.len()
    }
}

impl ExportUpload {
    /// About how many bytes this record takes in the copy.
    pub fn estimated_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES + self.upload_id.len() + self.kind.len()
    }
}

impl ExportGeneratedMedia {
    /// About how many bytes this record takes in the copy.
    pub fn estimated_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES
            + self.asset_id.len()
            + self.kind.len()
            + self.campaign.as_ref().map_or(0, String::len)
    }
}

/// The room left in a copy while its sections are collected. A caller takes each record's
/// estimated size as it adds the record, and stops with `SectionError::TooLarge` the moment the
/// copy could no longer fit, before collecting the rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExportBudget {
    remaining: usize,
}

impl ExportBudget {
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
                    .into_iter()
                    .map(|c| {
                        json!({
                            "template_id": c.template_id,
                            "name": c.name,
                            "summary": c.summary,
                            "details": c.details,
                        })
                    })
                    .collect(),
            ),
            (
                "campaign_excerpts",
                self.campaign_excerpts
                    .into_iter()
                    .map(|campaign| {
                        json!({
                            "campaign_id": campaign.campaign_id,
                            "campaign_name": campaign.campaign_name,
                            "role": campaign.role,
                            "entries": campaign.entries.into_iter().map(|entry| json!({
                                "entry_id": entry.entry_id,
                                "at_ms": entry.at_ms,
                                "text": entry.text,
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect(),
            ),
            (
                "usage_statements",
                self.usage_statements
                    .into_iter()
                    .map(|line| {
                        json!({
                            "reference": line.reference,
                            "at_ms": line.at_ms,
                            "what": line.what,
                            "campaign": line.campaign,
                            "direction": match line.direction {
                                ExportDirection::Charge => "charge",
                                ExportDirection::Credit => "credit",
                            },
                            "amount_micro_dollars": line.amount_micro_dollars,
                            "amount_usd_shown": line.amount_usd_shown,
                            "quantity": line.quantity.map(|quantity| json!({
                                "unit": quantity.unit,
                                "amount": quantity.amount,
                            })),
                            "status": line.status,
                        })
                    })
                    .collect(),
            ),
            (
                "uploads",
                self.uploads
                    .into_iter()
                    .map(|upload| {
                        json!({
                            "upload_id": upload.upload_id,
                            "kind": upload.kind,
                            "uploaded_at_ms": upload.uploaded_at_ms,
                            "size_bytes": upload.size_bytes,
                        })
                    })
                    .collect(),
            ),
            (
                "generated_media",
                self.generated_media
                    .into_iter()
                    .map(|media| {
                        json!({
                            "asset_id": media.asset_id,
                            "kind": media.kind,
                            "campaign": media.campaign,
                            "created_at_ms": media.created_at_ms,
                            "size_bytes": media.size_bytes,
                        })
                    })
                    .collect(),
            ),
        ]
    }
}

/// How many data actions (export requests and downloads) an account may take in a window, as the
/// service's throttle policy sets it. The port that records exports spends against it atomically.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    fn the_sections_are_written_under_their_fixed_keys_only() {
        let keys: Vec<&str> = ExportSections::default()
            .into_json()
            .iter()
            .map(|(key, _)| *key)
            .collect();
        assert_eq!(keys, crate::EXPORT_SECTIONS.to_vec());
    }
}
