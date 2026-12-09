//! Creating, archiving, unarchiving and deleting campaigns.

use std::time::Instant;

use df_types::{AccountId, CampaignId, OperationId, SessionId};

use super::{CampaignService, Ports, refuse};
use crate::{
    audit::{AuditLine, failure_word},
    draft::{DraftRow, DraftStepData},
    errors::{Outcome, Refusal},
    records::{CampaignRow, ContentRating, NewCampaign, RoomCodes},
    roles::Delegations,
    secrets::tagged_digest,
    store::{
        AccountDirectory, CampaignStore, FundingDirectory, ReplacementBinding, SessionDirectory,
    },
};

/// What a creator supplies.
#[derive(Debug, Clone)]
pub struct CreateCampaign {
    pub name: String,
    /// An adventure of the catalog that allows `content_rating` and `seat_count`.
    pub adventure_kind: String,
    pub seat_count: u32,
    pub content_rating: ContentRating,
    pub room_codes: RoomCodes,
    pub default_co_host_delegations: Delegations,
    pub operation: OperationId,
}

impl CreateCampaign {
    /// Play now's campaign: `adventure` (a catalog id) or the catalog's default, named for the
    /// adventure, with its largest party the table allows, room codes with approval and no co-host
    /// delegations. The rating is Mature: hosted play stays Mature (the owner's decision in
    /// `planning/pre-combat-play.md`: "content rating stays mature"), and the catalog refuses an
    /// adventure that does not allow it. An adventure the catalog does not list is `InvalidInput`.
    pub fn play_now(
        catalog: &crate::catalog::AdventureCatalog,
        tunables: &crate::config::Tunables,
        adventure: Option<&str>,
        operation: OperationId,
    ) -> Result<Self, Refusal> {
        let chosen = match adventure {
            Some(id) => catalog.get(id).ok_or(Refusal::InvalidInput)?,
            None => catalog.default_adventure(),
        };
        let request = Self {
            name: chosen.title.clone(),
            adventure_kind: chosen.id.clone(),
            seat_count: chosen.seats.maximum.min(tunables.maximum_seats),
            content_rating: ContentRating::Mature,
            room_codes: RoomCodes::WithApproval,
            default_co_host_delegations: Delegations::NONE,
            operation,
        };
        catalog.admit(
            &request.adventure_kind,
            request.content_rating,
            request.seat_count,
        )?;
        Ok(request)
    }
}

impl<P: Ports> CampaignService<P> {
    /// Creates the Play now campaign for `adventure` or the catalog's default
    /// ([`CreateCampaign::play_now`]).
    pub async fn play_now(
        &self,
        account: AccountId,
        operation: OperationId,
        adventure: Option<&str>,
    ) -> Outcome<CampaignRow> {
        let request = CreateCampaign::play_now(
            &self.inner.catalog,
            &self.inner.tunables,
            adventure,
            operation,
        )
        .map_err(crate::errors::Failure::Refused)?;
        let campaign = self.create_campaign(account, request).await?;
        // The operation's earlier campaign was withdrawn (its lobby lost a race for the host's one
        // table). It is never returned; the typed answer tells the host to press Play now again,
        // with a new operation, whether or not the winning table is still open.
        if campaign.status == crate::records::CampaignStatus::Deleting {
            return Err(crate::errors::Failure::Refused(
                crate::errors::Refusal::PlayNowWithdrawn,
            ));
        }
        // This operation's campaign already had its table, which is over (a live table is
        // resumed before this is reached): the same key never opens it again.
        if self.inner.store.campaign_had_session(campaign.id).await? {
            return Err(crate::errors::Failure::Refused(
                crate::errors::Refusal::PlayNowWithdrawn,
            ));
        }
        Ok(campaign)
    }

    /// The digest a replacement is bound under: the lobby it closes and the adventure it asks for.
    fn replacement_request(old_session: SessionId, adventure: &str) -> [u8; 32] {
        let mut text = String::from(adventure);
        text.push('|');
        for byte in old_session.as_bytes() {
            text.push_str(&format!("{byte:02x}"));
        }
        tagged_digest("df-campaign replacement v1", text.as_bytes())
    }

    /// Binds this operation's replacement (closing `old_session` for `adventure`) to `campaign`;
    /// see [`CampaignStore::bind_replacement`].
    pub async fn bind_replacement(
        &self,
        account: AccountId,
        operation: OperationId,
        old_session: SessionId,
        adventure: &str,
        campaign: CampaignId,
    ) -> Outcome<ReplacementBinding> {
        self.inner
            .store
            .bind_replacement(
                account,
                operation,
                Self::replacement_request(old_session, adventure),
                campaign,
                self.now_ms(),
            )
            .await
    }

    /// The binding this operation made for exactly this request, if any.
    pub async fn replacement(
        &self,
        account: AccountId,
        operation: OperationId,
        old_session: SessionId,
        adventure: &str,
    ) -> Outcome<Option<ReplacementBinding>> {
        self.inner
            .store
            .replacement(
                account,
                operation,
                Self::replacement_request(old_session, adventure),
                self.now_ms(),
            )
            .await
    }

    /// Records the lobby the bound replacement opened.
    pub async fn replacement_opened(
        &self,
        account: AccountId,
        operation: OperationId,
        old_session: SessionId,
        adventure: &str,
        session: SessionId,
    ) -> Outcome<()> {
        self.inner
            .store
            .replacement_opened(
                account,
                operation,
                Self::replacement_request(old_session, adventure),
                session,
                self.now_ms(),
            )
            .await
    }

    pub async fn update_settings(
        &self,
        account: AccountId,
        campaign: CampaignId,
        update: crate::draft::SettingsUpdate,
    ) -> Outcome<()> {
        self.change_allowed(account)?;
        update
            .validate(&self.inner.tunables, &self.inner.catalog)
            .map_err(crate::errors::Failure::Refused)?;
        let result = self
            .inner
            .store
            .update_settings(account, campaign, update, self.now_ms())
            .await;
        self.audit_campaign(
            "settings_changed",
            "campaign.settings_changed",
            campaign,
            account,
            &result,
        );
        result
    }

    pub async fn create_campaign(
        &self,
        account: AccountId,
        request: CreateCampaign,
    ) -> Outcome<CampaignRow> {
        let started = Instant::now();
        let tunables = &self.inner.tunables;
        let name = request.name.trim().to_owned();
        if name.is_empty()
            || name.chars().count() > 80
            || request.seat_count == 0
            || request.seat_count > tunables.maximum_seats
        {
            return refuse(Refusal::InvalidInput);
        }
        self.inner
            .catalog
            .admit(
                &request.adventure_kind,
                request.content_rating,
                request.seat_count,
            )
            .map_err(crate::errors::Failure::Refused)?;
        // Creating is a change like any other: the per-account limit comes before any read.
        self.change_allowed(account)?;
        let tenant = self.verified_creator(account).await?;
        let fingerprint = tagged_digest(
            "df-campaign create fingerprint v1",
            format!(
                "{}|{}|{}|{:?}|{:?}|{}",
                name,
                request.adventure_kind,
                request.seat_count,
                request.content_rating,
                request.room_codes,
                request.default_co_host_delegations.bits()
            )
            .as_bytes(),
        );
        let result = self
            .inner
            .store
            .create_campaign(
                NewCampaign {
                    tenant,
                    owner: account,
                    name,
                    adventure_kind: request.adventure_kind,
                    seat_count: request.seat_count,
                    content_rating: request.content_rating,
                    room_codes: request.room_codes,
                    default_co_host_delegations: request.default_co_host_delegations,
                },
                request.operation,
                fingerprint,
                self.now_ms(),
            )
            .await;
        match &result {
            Ok(created) => AuditLine::new("CAMPAIGN", "created")
                .campaign(created.id)
                .actor(account)
                .reason("ok")
                .ms(started.elapsed().as_millis())
                .emit("campaign.created"),
            Err(failure) => AuditLine::new("CAMPAIGN", "refused")
                .actor(account)
                .reason(failure_word(*failure))
                .emit("campaign.refused"),
        }
        result
    }

    /// The creator's tenant. A creator is an active account with a verified email, and a verified
    /// creator always has a tenant; both are checked here, not by a foreign key. An unverified
    /// email is its own refusal so the screen can offer B's resend.
    async fn verified_creator(&self, account: AccountId) -> Outcome<df_types::TenantId> {
        let Some(profile) = self.inner.accounts.profile(account).await? else {
            return refuse(Refusal::NotFound);
        };
        if !profile.status.is_active() {
            return refuse(Refusal::AccountClosing);
        }
        if !profile.verified {
            return refuse(Refusal::EmailUnverified);
        }
        match profile.tenant {
            Some(tenant) => Ok(tenant),
            None => refuse(Refusal::NotAllowed),
        }
    }

    /// Starting a draft and saving a step share one per-account limit.
    fn draft_save_allowed(&self, account: AccountId) -> Outcome<()> {
        let result = self
            .inner
            .throttles
            .draft_saves
            .attempt(account, self.now_ms());
        self.window_outcome(result, "CAMPAIGN", "campaign.draft_saturated")
    }

    /// Step 0 of the wizard: a draft with the defaults, at step 1.
    pub async fn start_draft(&self, account: AccountId) -> Outcome<DraftRow> {
        self.draft_save_allowed(account)?;
        let tenant = self.verified_creator(account).await?;
        let result = self
            .inner
            .store
            .start_draft(account, tenant, self.now_ms())
            .await;
        match &result {
            Ok(_) => AuditLine::new("CAMPAIGN", "draft_started")
                .actor(account)
                .reason("ok")
                .emit("campaign.draft_started"),
            Err(failure) => AuditLine::new("CAMPAIGN", "refused")
                .actor(account)
                .reason(failure_word(*failure))
                .emit("campaign.refused"),
        }
        result
    }

    pub async fn get_draft(&self, account: AccountId, draft: CampaignId) -> Outcome<DraftRow> {
        self.inner
            .store
            .get_draft(account, draft, self.now_ms())
            .await
    }

    /// Saves one step. A step is validated before anything is read, so an invalid body costs no
    /// transaction.
    pub async fn save_draft_step(
        &self,
        account: AccountId,
        draft: CampaignId,
        data: DraftStepData,
    ) -> Outcome<DraftRow> {
        data.validate(&self.inner.tunables, &self.inner.catalog)
            .map_err(crate::errors::Failure::Refused)?;
        self.draft_save_allowed(account)?;
        self.verified_creator(account).await?;
        let result = self
            .inner
            .store
            .save_draft_step(account, draft, data, self.now_ms())
            .await;
        match &result {
            Ok(saved) => AuditLine::new("CAMPAIGN", "step_saved")
                .campaign(saved.id)
                .actor(account)
                .reason("ok")
                .emit("campaign.step_saved"),
            Err(failure) => AuditLine::new("CAMPAIGN", "refused")
                .actor(account)
                .reason(failure_word(*failure))
                .emit("campaign.refused"),
        }
        result
    }

    /// Flips a finished draft to an active campaign. Idempotent by operation id.
    pub async fn finish_draft(
        &self,
        account: AccountId,
        draft: CampaignId,
        operation: OperationId,
    ) -> Outcome<CampaignRow> {
        let started = Instant::now();
        self.change_allowed(account)?;
        self.verified_creator(account).await?;
        let fingerprint = tagged_digest(
            "df-campaign finish fingerprint v1",
            draft.as_bytes().as_slice(),
        );
        let result = self
            .inner
            .store
            .finish_draft(
                account,
                draft,
                operation,
                fingerprint,
                &self.inner.catalog,
                self.now_ms(),
            )
            .await;
        match &result {
            Ok(created) => AuditLine::new("CAMPAIGN", "created")
                .campaign(created.id)
                .actor(account)
                .reason("ok")
                .ms(started.elapsed().as_millis())
                .emit("campaign.created"),
            Err(failure) => AuditLine::new("CAMPAIGN", "refused")
                .actor(account)
                .reason(failure_word(*failure))
                .emit("campaign.refused"),
        }
        result
    }

    fn audit_campaign(
        &self,
        verb: &'static str,
        event: &'static str,
        campaign: CampaignId,
        actor: AccountId,
        result: &Outcome<()>,
    ) {
        let line = match result {
            Ok(()) => AuditLine::new("CAMPAIGN", verb).reason("ok"),
            Err(failure) => AuditLine::new("CAMPAIGN", "refused").reason(failure_word(*failure)),
        };
        line.campaign(campaign)
            .actor(actor)
            .emit(if result.is_ok() {
                event
            } else {
                "campaign.refused"
            });
    }

    pub async fn archive(
        &self,
        actor: AccountId,
        campaign: CampaignId,
        typed_name: String,
    ) -> Outcome<()> {
        self.change_allowed(actor)?;
        self.authorize_owner_action(
            actor,
            campaign,
            &typed_name,
            &[crate::records::CampaignStatus::Active],
        )
        .await?;
        self.end_idle_lobby(actor, campaign).await?;
        let result = self
            .inner
            .store
            .archive_campaign(actor, campaign, typed_name, self.now_ms())
            .await;
        self.audit_campaign("archived", "campaign.archived", campaign, actor, &result);
        result
    }

    pub async fn unarchive(&self, actor: AccountId, campaign: CampaignId) -> Outcome<()> {
        self.change_allowed(actor)?;
        let result = self
            .inner
            .store
            .unarchive_campaign(actor, campaign, self.now_ms())
            .await;
        self.audit_campaign(
            "unarchived",
            "campaign.unarchived",
            campaign,
            actor,
            &result,
        );
        result
    }

    /// Withdraws a campaign Play now created and could not give a lobby. Only the host's campaign
    /// that has never had a session is withdrawn; the store decides that under the campaign lock,
    /// so a retry that opens the lobby at the same moment wins and the campaign is kept.
    pub async fn discard_unopened(&self, actor: AccountId, campaign: CampaignId) -> Outcome<()> {
        self.change_allowed(actor)?;
        let name = self.overview(actor, campaign).await?.campaign.name;
        let result = self
            .inner
            .store
            .discard_unopened_campaign(actor, campaign, name, self.now_ms())
            .await;
        self.audit_campaign("discarded", "campaign.discarded", campaign, actor, &result);
        result
    }

    /// Refuses, with nothing changed, an archive or delete the store would refuse for who the
    /// caller is: not a member (`NotFound`), not the owner (`OwnerOnly`), the wrong confirmation
    /// name (`ConfirmationRequired`) or a campaign whose status the action does not take
    /// (`CampaignUnavailable`; archive takes an active campaign, delete an active or archived one,
    /// as the store does). It runs before any lobby is ended, so a refused caller never ends a
    /// table or releases credit; the store repeats the check inside its own transaction.
    async fn authorize_owner_action(
        &self,
        actor: AccountId,
        campaign: CampaignId,
        typed_name: &str,
        statuses: &[crate::records::CampaignStatus],
    ) -> Outcome<()> {
        let Some(snapshot) = self.inner.store.member_snapshot(actor, campaign).await? else {
            return refuse(Refusal::NotFound);
        };
        if snapshot.status != crate::records::MemberStatus::Active {
            return refuse(Refusal::NotFound);
        }
        let Some(rows) = self.inner.store.campaign_overview(actor, campaign).await? else {
            return refuse(Refusal::NotFound);
        };
        if rows.campaign.owner != actor {
            return refuse(Refusal::OwnerOnly);
        }
        if rows.campaign.name != typed_name {
            return refuse(Refusal::ConfirmationRequired);
        }
        if !statuses.contains(&rows.campaign.status) {
            return refuse(Refusal::CampaignUnavailable);
        }
        Ok(())
    }

    /// Ends the campaign's idle lobby, and releases the credit allocated to it, before the
    /// campaign is archived or deleted by `actor` (already authorized): the campaign design lets
    /// an owner who is not the host archive or delete over an idle lobby, and the session owner
    /// (here, through [`FundingDirectory::end_lobby`]) is the one that ends it. A session past
    /// the lobby is left for the store's own refusal.
    async fn end_idle_lobby(&self, actor: AccountId, campaign: CampaignId) -> Outcome<()> {
        if let Some((session, phase)) = self.inner.sessions.live_session_of(campaign).await?
            && !phase.is_past_lobby()
        {
            self.inner
                .funding
                .end_lobby(actor, campaign, session)
                .await?;
        }
        Ok(())
    }

    pub async fn request_delete(
        &self,
        actor: AccountId,
        campaign: CampaignId,
        typed_name: String,
    ) -> Outcome<()> {
        self.change_allowed(actor)?;
        self.authorize_owner_action(
            actor,
            campaign,
            &typed_name,
            &[
                crate::records::CampaignStatus::Active,
                crate::records::CampaignStatus::Archived,
            ],
        )
        .await?;
        self.end_idle_lobby(actor, campaign).await?;
        let result = self
            .inner
            .store
            .request_delete(actor, campaign, typed_name, self.now_ms())
            .await;
        self.audit_campaign(
            "delete_requested",
            "campaign.delete_requested",
            campaign,
            actor,
            &result,
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Tunables, fakes::product_catalog};

    fn operation() -> OperationId {
        OperationId::from_bytes(&[7; 16]).unwrap()
    }

    #[test]
    fn play_now_without_a_choice_creates_the_catalog_default() {
        let request =
            CreateCampaign::play_now(&product_catalog(), &Tunables::default(), None, operation())
                .unwrap();
        assert_eq!(request.adventure_kind, "explore");
        assert_eq!(request.name, "Free Roam");
        assert_eq!(request.seat_count, 1);
    }

    #[test]
    fn play_now_takes_the_chosen_adventures_party_size_and_refuses_an_unlisted_one() {
        let catalog = product_catalog();
        let tunables = Tunables::default();
        let tomb = CreateCampaign::play_now(&catalog, &tunables, Some("town-to-tomb"), operation())
            .unwrap();
        assert_eq!(
            (tomb.adventure_kind.as_str(), tomb.seat_count),
            ("town-to-tomb", 2)
        );
        assert_eq!(
            CreateCampaign::play_now(&catalog, &tunables, Some("homebrew"), operation())
                .unwrap_err(),
            Refusal::InvalidInput
        );
    }

    #[test]
    fn play_now_is_always_mature_and_a_catalog_without_mature_is_refused() {
        let tunables = Tunables::default();
        let standard_only = crate::catalog::AdventureCatalog::parse(
            r#"{"schema":"dungeonflux.adventures/1","pictures":{"p":"a.webp"},
            "packs":{"k":"b.beats"},"adventures":[{"id":"a","title":"A","pitch":"P","picture":"p",
            "seats":{"min":1,"max":2},"ratings":["standard","gentle"],"default":true,
            "pack":"k"}]}"#,
        );
        assert_eq!(
            standard_only.unwrap_err(),
            crate::catalog::CatalogError::Invalid {
                entry: 0,
                field: "ratings"
            }
        );
        // Every launch adventure starts Mature.
        for adventure in product_catalog().adventures() {
            let request = CreateCampaign::play_now(
                &product_catalog(),
                &tunables,
                Some(&adventure.id),
                operation(),
            )
            .unwrap();
            assert_eq!(
                request.content_rating,
                ContentRating::Mature,
                "{}",
                adventure.id
            );
        }
    }

    #[test]
    fn a_catalog_the_table_cannot_seat_or_whose_pictures_are_missing_is_refused() {
        let catalog = product_catalog();
        assert_eq!(catalog.ensure_playable(4), Ok(()));
        assert_eq!(
            catalog.ensure_playable(0).unwrap_err(),
            crate::catalog::CatalogError::Unplayable("explore".to_owned())
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_eq!(catalog.check_pictures(&root), Ok(()));
        assert!(matches!(
            catalog.check_pictures(std::path::Path::new("no/such/root")),
            Err(crate::catalog::CatalogError::MissingAsset(_))
        ));
    }

    #[test]
    fn a_missing_catalog_file_is_a_typed_error() {
        let missing = std::path::Path::new("no/such/adventures.json");
        assert_eq!(
            crate::catalog::AdventureCatalog::load(missing),
            Err(crate::catalog::CatalogError::Unreadable)
        );
    }
}
