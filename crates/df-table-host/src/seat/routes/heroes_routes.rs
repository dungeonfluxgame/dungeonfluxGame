//! Saved-hero library routes: listing (`PLAY_HEROES`), chronicle decisions (`PLAY_HERO_CHRONICLE`),
//! renaming (`PLAY_HERO_RENAME`), deleting (`PLAY_HERO_DELETE`), portable passport export/import
//! (`PLAY_HERO_EXPORT`, `PLAY_HERO_IMPORT`), and verified account linking (`PLAY_HERO_ACCOUNT`).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;

use df_playground::seat::wire::{
    ChronicleDecision, HeroAccountLinkRequest, HeroChronicleEntry, HeroDeleteRequest,
    HeroExportRequest, HeroImportRequest, HeroPassportReply, HeroRenameRequest, HeroesReply,
};

use super::helpers::{
    allow_hero_import, answer_phone, authenticated_seat, check_seat_custody, checked_name,
    is_table_gathering, now_ms, rate_limited_response,
};
use crate::blocking::run_blocking;
use crate::dev_http::{read_body, reply};
use crate::seat::book::{Book, Books, VerifiedAccountId};
use crate::seat::key::KeyHash;
use crate::seat::request::SeatError;
use crate::state::AppState;

/// Key fields identifying a mirrored account hero file on disk for cleanup after rename or delete.
struct HeroMirrorKey {
    account_id: String,
    name: String,
    species: String,
    class: String,
}

fn hero_mirror_key(books: &Books, hero: u64) -> Option<HeroMirrorKey> {
    books.hero(hero).and_then(|existing| {
        existing.account_id.clone().map(|account_id| HeroMirrorKey {
            account_id,
            name: existing.name.clone(),
            species: existing.species.clone(),
            class: existing.class.clone(),
        })
    })
}

async fn remove_hero_mirror(state: &AppState, mirror: HeroMirrorKey) {
    let dir = state.seats().directory().to_path_buf();
    let _ = run_blocking(
        move || {
            crate::seat::book::remove_account_hero_mirror(
                &dir,
                &mirror.account_id,
                &mirror.name,
                &mirror.species,
                &mirror.class,
            );
            Ok::<_, ()>(())
        },
        (),
    )
    .await;
}

/// `GET PLAY_HEROES`.
pub(super) async fn heroes(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let key = KeyHash::from_headers(&headers)?;
        let _ = state.seats().import_account_heroes(&key).await;
        let mut open = state.seats().open().await?;
        let seat = open
            .books()
            .seat_of(&key)
            .ok_or(SeatError::UnknownKey)?
            .seat;
        let heroes = open.books().heroes_of(&key)?;
        drop(open);
        check_seat_custody(&state, seat).await?;
        Ok::<_, SeatError>(HeroesReply { heroes })
    }
    .await;
    reply(result)
}

/// `POST PLAY_HERO_CHRONICLE`: player's end-of-run choice to keep the adventure's story (and
/// optionally earned loot/progression) in their saved hero's backstory, or discard it ("it never
/// happened").
pub(super) async fn hero_chronicle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let decision: ChronicleDecision = read_body(bytes)?;
        let offer = state
            .seats()
            .scenario()
            .and_then(|scenario| scenario.take_pending_chronicle(record.seat))
            .ok_or(SeatError::NotApplied)?;
        let mut open = state.seats().open().await?;
        let card = if decision.keep_story {
            let entry = HeroChronicleEntry {
                adventure_id: offer.adventure_id,
                title: offer.title,
                summary: offer.summary,
                recorded_at_ms: now_ms(),
                fears_and_scars: offer.fears_and_scars,
            };
            let carry = decision.keep_items.then_some(offer.earned_carry_over);
            let card = open
                .books()
                .append_chronicle(&record.key, offer.hero_id, entry, carry)?;
            open.save(Book::Heroes).await?;
            card
        } else {
            open.books()
                .heroes_of(&record.key)?
                .into_iter()
                .find(|hero| hero.id == offer.hero_id)
                .ok_or(SeatError::UnknownHero {
                    hero: offer.hero_id,
                })?
        };
        drop(open);
        state.record_line(format!(
            "SEAT hero_chronicle seat={} hero={} kept={} items={}",
            record.seat, offer.hero_id, decision.keep_story, decision.keep_items
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_RENAME`: renames an owned saved hero.
pub(super) async fn hero_rename(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let HeroRenameRequest { hero, name } = read_body(bytes)?;
        let name = checked_name(&name)?;
        let mut open = state.seats().open().await?;
        let previous_mirror = hero_mirror_key(open.books(), hero);
        let card = open
            .books()
            .rename_hero(&record.key, hero, name.to_owned())?;
        open.save(Book::Heroes).await?;
        drop(open);
        if let Some(mirror) = previous_mirror
            && !mirror.name.eq_ignore_ascii_case(&card.name)
        {
            remove_hero_mirror(&state, mirror).await;
        }
        state.record_line(format!(
            "SEAT hero_renamed seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_DELETE`: deletes an owned saved hero (refused while in active play).
pub(super) async fn hero_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let HeroDeleteRequest { hero } = read_body(bytes)?;
        let gathering = is_table_gathering(&state).await;
        if !gathering && record.hero == Some(hero) {
            return Err(SeatError::NotApplied);
        }
        let mut open = state.seats().open().await?;
        let deleted_mirror = hero_mirror_key(open.books(), hero);
        open.books().delete_hero(&record.key, hero)?;
        open.save(Book::Seats).await?;
        open.save(Book::Heroes).await?;
        let heroes = open.books().heroes_of(&record.key)?;
        drop(open);
        if let Some(mirror) = deleted_mirror {
            remove_hero_mirror(&state, mirror).await;
        }
        state.record_line(format!(
            "SEAT hero_deleted seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(HeroesReply { heroes })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_EXPORT`: exports an owned hero as a portable `DFHERO1:...` passport code.
pub(super) async fn hero_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let HeroExportRequest { hero } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let code = open.books().export_hero(&record.key, hero)?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_exported seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(HeroPassportReply { hero, code })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_IMPORT`: imports a portable `DFHERO1:...` passport into the caller's library.
pub(super) async fn hero_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let record = match authenticated_seat(&state, &headers).await {
        Ok(record) => record,
        Err(error) => {
            return answer_phone::<df_playground::seat::wire::HeroCard>(&state, Err(error));
        }
    };
    if let Err(retry_after_s) = allow_hero_import(Arc::as_ptr(&state) as usize, record.seat) {
        state.record_line(format!(
            "SEAT hero_import_refused seat={} error=rate_limited retry_after_s={retry_after_s}",
            record.seat
        ));
        return rate_limited_response(retry_after_s);
    }
    let result = async {
        let HeroImportRequest { code } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let card = open.books().import_hero(&record.key, &code, now_ms())?;
        open.save(Book::Heroes).await?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_imported seat={} hero={}",
            record.seat, card.id
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_ACCOUNT`: links an owned hero (and the caller's seat, when upgrading from a
/// guest seat via a signed `DFACCT1:` grant) to a server-verified DungeonFlux account identifier.
/// Arbitrary unverified raw `account_id` strings are refused with `403 Forbidden`.
pub(super) async fn hero_account_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let HeroAccountLinkRequest { hero, account_id } = read_body(bytes)?;
        let secret = df_campaign::account_grant::secret_from_env();
        let verified = VerifiedAccountId::resolve(
            record.account_id.as_deref(),
            &account_id,
            secret.as_deref(),
            now_ms(),
        )?;
        let mut open = state.seats().open().await?;
        let card = open
            .books()
            .link_seat_hero_account(&record.key, hero, &verified)?;
        open.save(Book::Seats).await?;
        open.save(Book::Heroes).await?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_account_linked seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    let forbidden = matches!(result, Err(SeatError::NotApplied));
    let mut response = answer_phone(&state, result);
    if forbidden {
        *response.status_mut() = StatusCode::FORBIDDEN;
    }
    response
}
