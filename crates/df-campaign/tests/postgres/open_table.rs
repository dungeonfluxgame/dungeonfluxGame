//! The one-table-per-host rule on the paths that change who hosts or revive a campaign, and the
//! atomic withdrawal of a campaign that never opened a lobby.

use df_campaign::{
    errors::{Failure, Refusal, StoreError},
    join_invitation::JoinRole,
    records::{OldHostBecomes, TransferKind},
    store::{CampaignStore, NewProposal},
};
use df_types::{AccountId, CampaignId};

use crate::{fixture::World, membership::refusal_of};

/// A lobby row for `campaign`, as the runtime would write it.
async fn open_lobby(world: &World, campaign: CampaignId, number: u8) {
    world
        .db
        .admin
        .client
        .execute(
            "INSERT INTO df_runtime.table_sessions (session_id, campaign_id, phase) \
             VALUES ($1, $2, 'lobby')",
            &[&[number; 16].as_slice(), &campaign.as_bytes().as_slice()],
        )
        .await
        .unwrap();
}

async fn end_lobby(world: &World, campaign: CampaignId) {
    world
        .db
        .admin
        .client
        .execute(
            "UPDATE df_runtime.table_sessions SET phase = 'ended' WHERE campaign_id = $1",
            &[&campaign.as_bytes().as_slice()],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_campaign_that_never_had_a_session_is_withdrawn_and_one_that_did_is_kept() {
    let world = World::new("discard").await;
    let host = world.account(1).await;
    let empty = world.campaign(host, 4).await;
    world
        .store
        .discard_unopened_campaign(host, empty.id, empty.name.clone(), world.now())
        .await
        .unwrap();
    let opened = world.campaign_named(host, 4, "Second").await;
    open_lobby(&world, opened.id, 7).await;
    assert_eq!(
        refusal_of(
            world
                .store
                .discard_unopened_campaign(host, opened.id, opened.name.clone(), world.now())
                .await
        ),
        Refusal::SessionInProgress
    );
    // Even an ended session means the campaign was a table; it is never withdrawn as unopened.
    end_lobby(&world, opened.id).await;
    assert_eq!(
        refusal_of(
            world
                .store
                .discard_unopened_campaign(host, opened.id, opened.name, world.now())
                .await
        ),
        Refusal::SessionInProgress
    );
    world.cleanup().await;
}

#[tokio::test]
async fn a_host_transfer_is_refused_only_while_the_campaign_itself_has_a_live_table() {
    let world = World::new("transfertable").await;
    let owner = world.account(1).await;
    let guest = world.account(2).await;
    let campaign = world.campaign(owner, 4).await;
    // The guest hosts a live table of their own; that alone never blocks taking over this campaign.
    let guests_own = world.campaign_named(guest, 4, "Guest's table").await;
    open_lobby(&world, guests_own.id, 8).await;
    let guest_member = world
        .join(campaign.id, owner, guest, JoinRole::Player)
        .await;
    let proposal = world
        .store
        .propose_transfer(
            owner,
            campaign.id,
            NewProposal {
                kind: TransferKind::Host,
                to_member: guest_member,
                old_host_becomes: Some(OldHostBecomes::CoHost),
            },
            world.now(),
        )
        .await
        .unwrap();
    // This campaign has an open lobby: its table stays with its host until it ends.
    open_lobby(&world, campaign.id, 9).await;
    assert!(matches!(
        world
            .store
            .accept_transfer(guest, campaign.id, proposal, world.now())
            .await,
        Err(Failure::Store(StoreError::TableOpen))
    ));
    end_lobby(&world, campaign.id).await;
    world
        .store
        .accept_transfer(guest, campaign.id, proposal, world.now())
        .await
        .unwrap();
    world.cleanup().await;
}

#[tokio::test]
async fn unarchive_is_refused_only_when_the_campaign_has_a_live_table_and_the_host_has_another() {
    let world = World::new("unarchivetable").await;
    let host: AccountId = world.account(1).await;
    let first = world.campaign(host, 4).await;
    // The lobby is opened on the archived campaign directly (a runtime that raced the archive).
    world
        .store
        .archive_campaign(host, first.id, first.name.clone(), world.now())
        .await
        .unwrap();
    let second = world.campaign_named(host, 4, "Second").await;
    open_lobby(&world, second.id, 10).await;
    // With no live table of its own the archived campaign is restored whatever else the host runs.
    // (Checked second: first the lobby that would make it two.)
    open_lobby(&world, first.id, 9).await;
    assert!(matches!(
        world
            .store
            .unarchive_campaign(host, first.id, world.now())
            .await,
        Err(Failure::Store(StoreError::TableOpen))
    ));
    end_lobby(&world, second.id).await;
    world
        .store
        .unarchive_campaign(host, first.id, world.now())
        .await
        .unwrap();
    world.cleanup().await;
}

#[tokio::test]
async fn a_replacement_binding_is_stored_replayed_and_conflicts_on_a_changed_request() {
    use df_campaign::store::ReplacementBinding;
    let world = World::new("replacementbinding").await;
    let host: AccountId = world.account(1).await;
    let campaign = world.campaign(host, 4).await;
    let operation = crate::fixture::operation_id();
    let request = [7_u8; 32];
    let other_request = [8_u8; 32];
    assert_eq!(
        world
            .store
            .replacement(host, operation, request, world.now())
            .await
            .unwrap(),
        None
    );
    let bound = world
        .store
        .bind_replacement(host, operation, request, campaign.id, world.now())
        .await
        .unwrap();
    assert_eq!(
        bound,
        ReplacementBinding {
            campaign: campaign.id,
            opened: None,
            had_session: false
        }
    );
    // A repeat returns the first binding; a different request under the key is a conflict.
    assert_eq!(
        world
            .store
            .bind_replacement(host, operation, request, campaign.id, world.now())
            .await
            .unwrap(),
        bound
    );
    assert_eq!(
        refusal_of(
            world
                .store
                .replacement(host, operation, other_request, world.now())
                .await
        ),
        Refusal::OperationConflict
    );
    // A lobby opened without its record is still known: the binding never opens a second one.
    open_lobby(&world, campaign.id, 12).await;
    assert!(
        world
            .store
            .replacement(host, operation, request, world.now())
            .await
            .unwrap()
            .unwrap()
            .had_session
    );
    let session = df_types::SessionId::from_bytes(&[12; 16]).unwrap();
    world
        .store
        .replacement_opened(host, operation, request, session, world.now())
        .await
        .unwrap();
    assert_eq!(
        world
            .store
            .replacement(host, operation, request, world.now())
            .await
            .unwrap()
            .unwrap()
            .opened,
        Some(session)
    );
    world.cleanup().await;
}

#[tokio::test]
async fn archive_and_delete_block_only_a_session_with_funding_open_or_playing() {
    let world = World::new("idlelobby").await;
    let owner: AccountId = world.account(1).await;
    let campaign = world.campaign(owner, 4).await;
    open_lobby(&world, campaign.id, 13).await;
    let set_phase = async |phase: &str| {
        world
            .db
            .admin
            .client
            .execute("UPDATE df_runtime.table_sessions SET phase = $1", &[&phase])
            .await
            .unwrap();
    };
    let refused = async |name: &str| {
        let archive = world
            .store
            .archive_campaign(owner, campaign.id, campaign.name.clone(), world.now())
            .await;
        let delete = world
            .store
            .request_delete(owner, campaign.id, campaign.name.clone(), world.now())
            .await;
        assert_eq!(refusal_of(archive), Refusal::SessionInProgress, "{name}");
        assert_eq!(refusal_of(delete), Refusal::SessionInProgress, "{name}");
    };
    // Preparing with its funding open, and playing, block both.
    set_phase("preparing").await;
    world
        .db
        .admin
        .client
        .execute(
            "INSERT INTO finance.session_funding (session_id, status) VALUES ($1, 'open')",
            &[&[13_u8; 16].as_slice()],
        )
        .await
        .unwrap();
    refused("preparing, funding open").await;
    set_phase("active").await;
    refused("playing").await;
    // Preparing with funding not open is not past the lobby, and neither is an idle lobby: an
    // owner who is not the host is never locked out by either.
    world
        .db
        .admin
        .client
        .execute("UPDATE finance.session_funding SET status = 'closed'", &[])
        .await
        .unwrap();
    set_phase("preparing").await;
    world
        .store
        .archive_campaign(owner, campaign.id, campaign.name.clone(), world.now())
        .await
        .unwrap();
    world.cleanup().await;
}

#[tokio::test]
async fn existing_campaigns_of_the_shipped_adventures_become_mature() {
    let world = World::new("maturemigration").await;
    let owner: AccountId = world.account(1).await;
    let shipped = world.campaign(owner, 4).await;
    let other = world.campaign_named(owner, 4, "Other").await;
    let admin = &world.db.admin.client;
    admin
        .execute(
            "UPDATE campaigns.campaign SET content_rating = 'standard', adventure_kind = 'explore' \
             WHERE campaign_id = $1",
            &[&shipped.id.as_bytes().as_slice()],
        )
        .await
        .unwrap();
    admin
        .execute(
            "UPDATE campaigns.campaign SET content_rating = 'standard' WHERE campaign_id = $1",
            &[&other.id.as_bytes().as_slice()],
        )
        .await
        .unwrap();
    admin
        .batch_execute(include_str!(
            "../../../df-persistence/migrations/0074_campaigns_mature.sql"
        ))
        .await
        .unwrap();
    let rating = async |campaign: df_types::CampaignId| -> String {
        admin
            .query_one(
                "SELECT content_rating FROM campaigns.campaign WHERE campaign_id = $1",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0)
    };
    assert_eq!(rating(shipped.id).await, "mature");
    // A campaign of an adventure the catalog does not list is left for the service to refuse.
    assert_eq!(rating(other.id).await, "standard");
    let default: String = admin
        .query_one(
            "SELECT column_default FROM information_schema.columns \
             WHERE table_schema = 'campaigns' AND table_name = 'campaign' \
               AND column_name = 'content_rating'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(default.contains("mature"), "{default}");
    world.cleanup().await;
}
