//! Hero library operations on [`Books`]: ownership, selection, look-pack locking, backstory &
//! chronicle updates, portable passport export/import, and account-mirror merging.

use df_playground::look::wire::{HeroPack, LookDraft, PackItem, PackStatus};
use df_playground::seat::wire::{
    HeroCard, HeroCarryOver, HeroChronicleEntry, MAX_HERO_CHRONICLE_ENTRIES, SeatCard,
};

use crate::limits::MAXIMUM_HEROES;
use crate::seat::key::KeyHash;
use crate::seat::passport::{self, HeroPassportV1};
use crate::seat::request::SeatError;

use super::mirrors::AccountHeroMirror;
use super::{
    Books, HeroOwner, HeroRecord, Holder, MAX_HEROES_PER_OWNER, SeatRecord, VerifiedAccountId,
};

impl Books {
    /// The owner of the heroes of the player at `record`.
    fn hero_owner(record: &SeatRecord) -> HeroOwner {
        match record.holder {
            Holder::Guest => HeroOwner::Key {
                key: record.key.clone(),
            },
            Holder::Friend { profile } => HeroOwner::Friend { profile },
        }
    }

    /// Whether `record` owns `hero` (directly by key/friend profile, or via matching account ID).
    fn seat_owns_hero(record: &SeatRecord, hero: &HeroRecord) -> bool {
        hero.owner == Self::hero_owner(record)
            || record.account_id.as_ref().is_some_and(|account| {
                hero.account_id.as_ref() == Some(account) && hero.owner != HeroOwner::Shared
            })
    }

    /// Number of non-shared heroes owned by `record` (by seat key, friend profile, or account).
    fn owned_hero_count(&self, record: &SeatRecord) -> usize {
        self.heroes
            .iter()
            .filter(|hero| Self::seat_owns_hero(record, hero))
            .count()
    }

    /// Makes `hero`, one of the player's own heroes (including cross-account synced heroes) or an
    /// unclaimed shared starter hero, the one they play at their seat.
    pub(crate) fn choose_hero(&mut self, key: &KeyHash, hero: u64) -> Result<SeatCard, SeatError> {
        let record = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let seat_num = record.seat;
        let taken_by_other = self
            .seats
            .iter()
            .any(|other| other.seat != seat_num && other.hero == Some(hero));
        let allowed = self.heroes.iter().any(|known| {
            known.id == hero
                && (Self::seat_owns_hero(record, known)
                    || (known.owner == HeroOwner::Shared && !taken_by_other))
        });
        if !allowed {
            return Err(SeatError::UnknownHero { hero });
        }
        let record = self
            .seats
            .iter_mut()
            .find(|record| &record.key == key)
            .ok_or(SeatError::UnknownKey)?;
        record.hero = Some(hero);
        let record = record.clone();
        Ok(self.card_of(&record))
    }

    pub(crate) fn hero(&self, hero: u64) -> Option<&HeroRecord> {
        self.heroes.iter().find(|known| known.id == hero)
    }

    fn hero_mut(&mut self, hero: u64) -> Result<&mut HeroRecord, SeatError> {
        self.heroes
            .iter_mut()
            .find(|known| known.id == hero)
            .ok_or(SeatError::UnknownHero { hero })
    }

    /// Points `hero` at its locked-in portrait (`look`).
    pub(crate) fn set_portrait(
        &mut self,
        hero: u64,
        portrait: Option<String>,
    ) -> Result<(), SeatError> {
        self.hero_mut(hero)?.portrait = portrait;
        Ok(())
    }

    /// Sets how item `item` of `hero`'s pack stands (`look`).
    pub(crate) fn set_pack(
        &mut self,
        hero: u64,
        item: PackItem,
        status: PackStatus,
    ) -> Result<(), SeatError> {
        self.hero_mut(hero)?.pack.set(item, status);
        Ok(())
    }

    /// Locks `hero` in with its portrait (none when it failed) and its look, every pack item
    /// pending, in one change, so nothing else starts the pack meanwhile.
    pub(crate) fn lock_hero(
        &mut self,
        hero: u64,
        portrait: Option<String>,
        look: Option<LookDraft>,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.locked = true;
        record.portrait = portrait;
        record.look = look;
        for item in PackItem::ALL {
            record.pack.set(item, PackStatus::Pending);
        }
        Ok(())
    }

    /// Reopens a locked-in hero for look editing, keeping its portrait, look, and pack intact.
    pub(crate) fn unlock_hero(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.locked = false;
        Ok(())
    }

    /// Saves the hero's flavour-only quick-hit and detailed backstory. When no base snapshot
    /// exists yet, seeds `base_backstory` so future campaign edits can reset or promote cleanly.
    pub(crate) fn set_backstory(
        &mut self,
        hero: u64,
        backstory: df_playground::pages::creation::HeroBackstory,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if record.base_backstory.is_empty() && !backstory.is_empty() {
            record.base_backstory = backstory.clone();
            record.revision = record.revision.max(1);
        }
        record.backstory = backstory;
        Ok(())
    }

    /// Snapshots the hero's base picks and backstory when saved/submitted, bumping `revision`.
    pub(crate) fn snapshot_base(
        &mut self,
        hero: u64,
        picks: std::collections::BTreeMap<String, String>,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if record.base_picks.is_empty() && !picks.is_empty() {
            record.base_picks = picks;
        }
        if record.base_backstory.is_empty() && !record.backstory.is_empty() {
            record.base_backstory = record.backstory.clone();
        }
        record.revision = record.revision.saturating_add(1);
        Ok(())
    }

    /// Resets the hero's active backstory back to its saved base snapshot for a fresh campaign.
    pub(crate) fn reset_backstory_to_base(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if !record.base_backstory.is_empty() {
            record.backstory = record.base_backstory.clone();
        }
        Ok(())
    }

    /// Promotes the hero's current campaign backstory changes into its permanent base snapshot.
    pub(crate) fn promote_backstory_to_base(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.base_backstory = record.backstory.clone();
        record.revision = record.revision.saturating_add(1);
        Ok(())
    }

    /// Ties an owned saved hero (and its seat, if not already bound) to a server-verified
    /// DungeonFlux account identifier.
    pub(crate) fn link_hero_account(
        &mut self,
        seat: u64,
        hero: u64,
        account: &VerifiedAccountId,
    ) -> Result<(), SeatError> {
        let caller = self
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?
            .clone();
        if caller
            .account_id
            .as_deref()
            .is_some_and(|existing| existing != account.as_str())
        {
            return Err(SeatError::NotApplied);
        }
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        record.account_id = Some(account.as_str().to_owned());
        record.revision = record.revision.saturating_add(1);
        if let Some(seat_record) = self.seats.iter_mut().find(|entry| entry.seat == seat) {
            seat_record.account_id = Some(account.as_str().to_owned());
        }
        Ok(())
    }

    /// Claims the pack items of `hero` to make, marking them pending in the same change: `item`
    /// unless it is being made, or every item `unmade` takes. The portrait goes first when the
    /// hero has none, as every other item is made from it.
    pub(crate) fn claim_pack(
        &mut self,
        hero: u64,
        item: Option<PackItem>,
        unmade: impl Fn(&PackStatus) -> bool,
    ) -> Result<Vec<PackItem>, SeatError> {
        let record = self.hero_mut(hero)?;
        // A hero not locked in has no pack to make yet.
        if !record.locked {
            return Ok(Vec::new());
        }
        let mut items: Vec<PackItem> = match item {
            Some(item) if *record.pack.get(item) != PackStatus::Pending => vec![item],
            Some(_) => Vec::new(),
            None => PackItem::ALL
                .into_iter()
                .filter(|item| unmade(record.pack.get(*item)))
                .collect(),
        };
        if record.portrait.is_none() {
            items.sort_by_key(|item| *item != PackItem::Portrait);
        }
        for item in &items {
            record.pack.set(*item, PackStatus::Pending);
        }
        Ok(items)
    }

    pub(crate) fn heroes_of(&self, key: &KeyHash) -> Result<Vec<HeroCard>, SeatError> {
        let record = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let seat_num = record.seat;
        Ok(self
            .heroes
            .iter()
            .filter(|hero| {
                Self::seat_owns_hero(record, hero)
                    || (hero.owner == HeroOwner::Shared
                        && !self
                            .seats
                            .iter()
                            .any(|other| other.seat != seat_num && other.hero == Some(hero.id)))
            })
            .map(hero_card)
            .collect())
    }

    /// Appends a completed-adventure memory to an owned hero's permanent chronicle (capped at
    /// `MAX_HERO_CHRONICLE_ENTRIES`) and optionally merges cross-campaign carried gold/XP/items.
    pub(crate) fn append_chronicle(
        &mut self,
        key: &KeyHash,
        hero: u64,
        entry: HeroChronicleEntry,
        carry_over: Option<HeroCarryOver>,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        passport::merge_fears(&mut record.fears_and_scars, &entry.fears_and_scars);
        record.chronicle.push(entry);
        if record.chronicle.len() > MAX_HERO_CHRONICLE_ENTRIES {
            let drop_count = record.chronicle.len() - MAX_HERO_CHRONICLE_ENTRIES;
            record.chronicle.drain(..drop_count);
        }
        if let Some(earned) = carry_over {
            passport::merge_carry_over(&mut record.carry_over, earned);
        }
        record.revision = record.revision.saturating_add(1);
        Ok(hero_card(record))
    }

    /// Renames an owned hero (refusing shared starter heroes or another player's hero).
    pub(crate) fn rename_hero(
        &mut self,
        key: &KeyHash,
        hero: u64,
        name: String,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        record.name = name;
        record.revision = record.revision.saturating_add(1);
        Ok(hero_card(record))
    }

    /// Deletes an owned hero from the library and clears any seat selection pointing to it.
    /// Shared starter heroes and another player's heroes are refused.
    pub(crate) fn delete_hero(&mut self, key: &KeyHash, hero: u64) -> Result<(), SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let index = self
            .heroes
            .iter()
            .position(|known| known.id == hero && Self::seat_owns_hero(&caller, known))
            .ok_or(SeatError::UnknownHero { hero })?;
        self.heroes.remove(index);
        for seat in &mut self.seats {
            if seat.hero == Some(hero) {
                seat.hero = None;
            }
        }
        Ok(())
    }

    /// Links an owned hero (and the caller's seat, if not already bound) to a server-verified
    /// DungeonFlux account ID so heroes tied to that account are visible across devices/seats.
    pub(crate) fn link_seat_hero_account(
        &mut self,
        key: &KeyHash,
        hero: u64,
        account: &VerifiedAccountId,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        if caller
            .account_id
            .as_deref()
            .is_some_and(|existing| existing != account.as_str())
        {
            return Err(SeatError::NotApplied);
        }
        let linked = Some(account.as_str().to_owned());
        let card = {
            let record = self.hero_mut(hero)?;
            if !Self::seat_owns_hero(&caller, record) {
                return Err(SeatError::UnknownHero { hero });
            }
            record.account_id = linked.clone();
            record.revision = record.revision.saturating_add(1);
            hero_card(record)
        };
        if let Some(seat) = self.seats.iter_mut().find(|seat| &seat.key == key) {
            seat.account_id = linked;
        }
        Ok(card)
    }

    /// Exports an owned hero as a server-signed `DFHERO1:<base64url>.<mac>` passport code.
    pub(crate) fn export_hero(&self, key: &KeyHash, hero: u64) -> Result<String, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let record = self
            .heroes
            .iter()
            .find(|known| known.id == hero && Self::seat_owns_hero(caller, known))
            .ok_or(SeatError::UnknownHero { hero })?;
        let payload = HeroPassportV1 {
            version: 1,
            name: record.name.clone(),
            species: record.species.clone(),
            class: record.class.clone(),
            portrait: record.portrait.clone(),
            pack: record.pack.clone(),
            locked: record.locked,
            look: record.look.clone(),
            backstory: record.backstory.clone(),
            base_backstory: record.base_backstory.clone(),
            base_picks: record.base_picks.clone(),
            chronicle: record.chronicle.clone(),
            carry_over: record.carry_over.clone(),
            account_id: record.account_id.clone(),
            fears_and_scars: record.fears_and_scars.clone(),
        };
        passport::encode_signed(&payload, &self.passport_key).map_err(|_| SeatError::NotApplied)
    }

    /// Imports a portable `DFHERO1:<base64url>[.<mac>]` passport into the caller's hero library.
    ///
    /// Passports that do not carry a valid server HMAC-SHA256 tag for this host's signing key have
    /// `carry_over` stripped and `locked` reset to `false` so untrusted clients can never forge
    /// gold, XP, items, or lock state.
    pub(crate) fn import_hero(
        &mut self,
        key: &KeyHash,
        code: &str,
        now_ms: u64,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        if self.heroes.len() >= MAXIMUM_HEROES
            || self.owned_hero_count(&caller) >= MAX_HEROES_PER_OWNER
        {
            return Err(SeatError::HeroesFull);
        }
        let decoded = passport::decode_verified(code, &self.passport_key)
            .map_err(|_| SeatError::NotApplied)?;
        let authentic = decoded.authentic;
        let decoded = decoded.passport;
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        // Bind strictly to the caller's authenticated account and strip media filenames so an
        // import can never forge signed media links. Only server-authenticated passports preserve
        // `locked` and `carry_over` (gold, XP, items).
        let account_id = caller.account_id.clone();
        let locked = authentic && decoded.locked;
        let carry_over = if authentic {
            decoded.carry_over
        } else {
            HeroCarryOver::default()
        };
        let hero = HeroRecord {
            id,
            owner: Self::hero_owner(&caller),
            name: decoded.name,
            species: decoded.species,
            class: decoded.class,
            portrait: None,
            pack: HeroPack::default(),
            locked,
            look: decoded.look,
            backstory: decoded.backstory,
            base_backstory: decoded.base_backstory,
            base_picks: decoded.base_picks,
            revision: 1,
            account_id,
            chronicle: decoded.chronicle,
            carry_over,
            fears_and_scars: decoded.fears_and_scars,
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: Some(now_ms),
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
    }

    /// Adds a locked shared starter hero any seated player can pick (one seat at a time).
    /// Idempotent by `(name, species, class)` among existing shared heroes.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn add_shared_starter(
        &mut self,
        name: &str,
        species: &str,
        class: &str,
        portrait: Option<String>,
        headshot: Option<String>,
        sheet_picture: Option<String>,
    ) -> Result<HeroCard, SeatError> {
        if let Some(existing) = self.heroes.iter().find(|hero| {
            hero.owner == HeroOwner::Shared
                && hero.name == name
                && hero.species == species
                && hero.class == class
        }) {
            return Ok(hero_card(existing));
        }
        if self.heroes.len() >= MAXIMUM_HEROES {
            return Err(SeatError::HeroesFull);
        }
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let ready_status = |pic: Option<String>| match pic {
            Some(picture) => PackStatus::Ready { picture },
            None => PackStatus::default(),
        };
        let pack = HeroPack {
            sheet: ready_status(sheet_picture),
            headshot: ready_status(headshot),
            portrait: ready_status(portrait.clone()),
            ready: ready_status(portrait.clone()),
        };
        let hero = HeroRecord {
            id,
            owner: HeroOwner::Shared,
            name: name.to_owned(),
            species: species.to_owned(),
            class: class.to_owned(),
            portrait,
            pack,
            locked: true,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: std::collections::BTreeMap::new(),
            revision: 1,
            account_id: None,
            chronicle: Vec::new(),
            carry_over: HeroCarryOver::default(),
            fears_and_scars: Vec::new(),
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: None,
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
    }

    /// Adds a hero for the player at `seat`.
    pub(crate) fn add_hero(
        &mut self,
        seat: u64,
        name: &str,
        species: &str,
        class: &str,
    ) -> Result<HeroCard, SeatError> {
        let record = self
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        if self.heroes.len() >= MAXIMUM_HEROES
            || self.owned_hero_count(record) >= MAX_HEROES_PER_OWNER
        {
            return Err(SeatError::HeroesFull);
        }
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let hero = HeroRecord {
            id,
            owner: Self::hero_owner(record),
            name: name.to_owned(),
            species: species.to_owned(),
            class: class.to_owned(),
            portrait: None,
            pack: HeroPack::default(),
            locked: false,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: std::collections::BTreeMap::new(),
            revision: 0,
            account_id: record.account_id.clone(),
            chronicle: Vec::new(),
            carry_over: HeroCarryOver::default(),
            fears_and_scars: Vec::new(),
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: None,
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
    }

    /// Snapshot of all non-shared heroes tied to a signed-in account, for cross-session mirroring.
    pub(crate) fn account_heroes_snapshot(&self) -> Vec<HeroRecord> {
        self.heroes
            .iter()
            .filter(|hero| {
                hero.owner != HeroOwner::Shared
                    && hero
                        .account_id
                        .as_deref()
                        .is_some_and(|id| !id.trim().is_empty())
            })
            .cloned()
            .collect()
    }

    /// Merges cross-session mirrored heroes owned by the caller's signed-in account into this
    /// session's hero library, preserving local hero ids and refreshing older revisions in place.
    /// Returns `true` when at least one hero was imported or updated.
    pub(crate) fn merge_account_mirrors(
        &mut self,
        key: &KeyHash,
        mirrors: Vec<AccountHeroMirror>,
    ) -> Result<bool, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let Some(account_id) = caller
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return Ok(false);
        };
        let mut changed = false;
        for mirror in mirrors {
            if mirror.account_id.trim() != account_id {
                continue;
            }
            if let Some(existing) = self.heroes.iter_mut().find(|hero| {
                hero.owner != HeroOwner::Shared
                    && hero.account_id.as_deref() == Some(account_id)
                    && hero.name.eq_ignore_ascii_case(&mirror.name)
                    && hero.species.eq_ignore_ascii_case(&mirror.species)
                    && hero.class.eq_ignore_ascii_case(&mirror.class)
            }) {
                let newer = mirror.revision > existing.revision
                    || (!existing.locked && mirror.locked)
                    || (existing.portrait.is_none() && mirror.portrait.is_some());
                if newer {
                    let id = existing.id;
                    let owner = existing.owner.clone();
                    *existing = mirror.into_hero_record(id, owner);
                    changed = true;
                }
                continue;
            }
            if self.heroes.len() >= MAXIMUM_HEROES
                || self.owned_hero_count(&caller) >= MAX_HEROES_PER_OWNER
            {
                break;
            }
            let id = self
                .heroes
                .iter()
                .map(|hero| hero.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let record = mirror.into_hero_record(id, Self::hero_owner(&caller));
            self.heroes.push(record);
            changed = true;
        }
        Ok(changed)
    }
}

fn hero_card(hero: &HeroRecord) -> HeroCard {
    HeroCard {
        id: hero.id,
        name: hero.name.clone(),
        species: hero.species.clone(),
        class: hero.class.clone(),
        portrait: hero.portrait.clone(),
        pack: hero.pack.clone(),
        last_played_ms: hero.last_played_ms,
        chronicle: hero.chronicle.clone(),
        carry_over: hero.carry_over.clone(),
        account_id: hero.account_id.clone(),
        fears_and_scars: hero.fears_and_scars.clone(),
    }
}
