//! Which phone may play which hero: the port where a table binds hero control to its seats
//! (planning/battle-integration.md, "Seat binding"). Every phone request that names a hero (its
//! view, claim, release and act) is checked here before the battle is touched. The development
//! host has no seats: [`OpenSeats`] lets any phone play any hero, as the dev claim always has.
use std::future::{Future, ready};
use std::pin::Pin;

use axum::http::HeaderMap;

use df_battle_hand::wire::HandError;

/// The answer of a [`HeroSeats`] check, awaited by the route.
pub type SeatCheck<'a> = Pin<Box<dyn Future<Output = Result<(), HandError>> + Send + 'a>>;

/// Decides whether the phone that sent a request may play a hero. A table implements it over its
/// seat book: the request's seat key (in `headers`) names a seat, and the seat's hero must be
/// `hero`; otherwise [`HandError::NotYourHero`] (or [`HandError::UnknownHero`] for a hero no seat
/// plays). It answers only from what the table already holds; it never changes the battle.
pub trait HeroSeats: Send + Sync {
    fn check<'a>(&'a self, headers: &'a HeaderMap, level: &'a str, hero: &'a str) -> SeatCheck<'a>;
}

/// Development seats: any phone plays any hero.
pub struct OpenSeats;

impl HeroSeats for OpenSeats {
    fn check<'a>(&'a self, _: &'a HeaderMap, _: &'a str, _: &'a str) -> SeatCheck<'a> {
        Box::pin(ready(Ok(())))
    }
}
