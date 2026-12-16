//! The players books of the dev host: the seat book (key hash to seat), the friends book (the
//! account holder's friend profiles; the dev host has no accounts, so this stands in for them),
//! the hero library and the requests waiting for the host's approval.
//!
//! The three books are files in the playground's `players` directory, each written whole or not at
//! all; the requests live in memory only, so a phone whose request a restart forgot asks again.
//! Every decision here is plain and synchronous over `Books`; reading and writing the files is
//! blocking work the caller runs off the async workers.

mod heroes;
mod mirrors;
mod seats;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use self::mirrors::{
    load_account_hero_mirrors, mirror_account_heroes, playground_root_from_players_dir,
    remove_account_hero_mirror, sanitize_account_id,
};
pub(crate) use self::seats::write_book;
pub(crate) use self::types::{
    Book, BookWrite, Books, HeroOwner, HeroRecord, Holder, MAX_HEROES_PER_OWNER, PLAYERS_DIRECTORY,
    SeatRecord, VerifiedAccountId,
};
