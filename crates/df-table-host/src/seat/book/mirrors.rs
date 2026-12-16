//! Cross-session account hero and media mirroring under
//! `<playground_root>/accounts/<sanitized_account_id>/{heroes,media}/` (`ALPHA-051`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use df_playground::look::wire::{HeroPack, LookDraft, PackItem};
use df_playground::seat::wire::{HeroCarryOver, HeroChronicleEntry, hex_digits};

use super::{HeroOwner, HeroRecord, PLAYERS_DIRECTORY};

const ACCOUNTS_DIRECTORY: &str = "accounts";
const ACCOUNT_HEROES_DIRECTORY: &str = "heroes";
const ACCOUNT_MEDIA_DIRECTORY: &str = "media";
const PLAYGROUND_MEDIA_DIRECTORY: &str = "media";
const SESSIONS_DIRECTORY: &str = "sessions";

/// Cross-session account hero mirror stored under
/// `<playground_root>/accounts/<sanitized_account_id>/heroes/<mirror_key>.json` (`ALPHA-051`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AccountHeroMirror {
    pub(crate) account_id: String,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait: Option<String>,
    #[serde(default)]
    pub(crate) pack: HeroPack,
    #[serde(default)]
    pub(crate) locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) look: Option<LookDraft>,
    #[serde(default)]
    pub(crate) backstory: df_playground::pages::creation::HeroBackstory,
    #[serde(default)]
    pub(crate) base_backstory: df_playground::pages::creation::HeroBackstory,
    #[serde(default)]
    pub(crate) base_picks: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) chronicle: Vec<HeroChronicleEntry>,
    #[serde(default)]
    pub(crate) carry_over: HeroCarryOver,
    #[serde(default)]
    pub(crate) fears_and_scars: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_played_ms: Option<u64>,
}

impl AccountHeroMirror {
    fn from_record(hero: &HeroRecord) -> Option<Self> {
        if hero.owner == HeroOwner::Shared {
            return None;
        }
        let account_id = hero
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())?
            .to_owned();
        Some(Self {
            account_id,
            name: hero.name.clone(),
            species: hero.species.clone(),
            class: hero.class.clone(),
            portrait: hero.portrait.clone(),
            pack: hero.pack.clone(),
            locked: hero.locked,
            look: hero.look.clone(),
            backstory: hero.backstory.clone(),
            base_backstory: hero.base_backstory.clone(),
            base_picks: hero.base_picks.clone(),
            revision: hero.revision,
            chronicle: hero.chronicle.clone(),
            carry_over: hero.carry_over.clone(),
            fears_and_scars: hero.fears_and_scars.clone(),
            last_played_ms: hero.last_played_ms,
        })
    }

    pub(super) fn into_hero_record(self, id: u64, owner: HeroOwner) -> HeroRecord {
        HeroRecord {
            id,
            owner,
            name: self.name,
            species: self.species,
            class: self.class,
            portrait: self.portrait,
            pack: self.pack,
            locked: self.locked,
            look: self.look,
            backstory: self.backstory,
            base_backstory: self.base_backstory,
            base_picks: self.base_picks,
            revision: self.revision,
            account_id: Some(self.account_id),
            chronicle: self.chronicle,
            carry_over: self.carry_over,
            fears_and_scars: self.fears_and_scars,
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: self.last_played_ms,
        }
        .settled()
    }
}

/// Resolves `<playground_root>` from either `<root>/sessions/<sid>/players` or `<root>/players`,
/// falling back to `players_dir` for standalone unit-test directories.
pub(crate) fn playground_root_from_players_dir(players_dir: &Path) -> PathBuf {
    if players_dir.file_name() == Some(OsStr::new(PLAYERS_DIRECTORY))
        && let Some(parent) = players_dir.parent()
    {
        if let Some(grandparent) = parent.parent()
            && grandparent.file_name() == Some(OsStr::new(SESSIONS_DIRECTORY))
            && let Some(root) = grandparent.parent()
        {
            return root.to_path_buf();
        }
        return parent.to_path_buf();
    }
    players_dir.to_path_buf()
}

/// Sanitizes an account identifier into a single path-safe directory name.
pub(crate) fn sanitize_account_id(account_id: &str) -> Option<String> {
    let trimmed = account_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed.len() <= 64
        && trimmed != "."
        && trimmed != ".."
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if clean {
        return Some(trimmed.to_owned());
    }
    let prefix: String = trimmed
        .chars()
        .take(32)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let digest = hex_digits(&Sha256::digest(trimmed.as_bytes()));
    let short = &digest[..16];
    let prefix = prefix.trim_matches('_');
    if prefix.is_empty() {
        Some(format!("acct-{short}"))
    } else {
        Some(format!("{prefix}-{short}"))
    }
}

pub(crate) fn account_heroes_dir(playground_root: &Path, account_id: &str) -> Option<PathBuf> {
    let safe = sanitize_account_id(account_id)?;
    Some(
        playground_root
            .join(ACCOUNTS_DIRECTORY)
            .join(safe)
            .join(ACCOUNT_HEROES_DIRECTORY),
    )
}

pub(crate) fn account_media_dir(playground_root: &Path, account_id: &str) -> Option<PathBuf> {
    let safe = sanitize_account_id(account_id)?;
    Some(
        playground_root
            .join(ACCOUNTS_DIRECTORY)
            .join(safe)
            .join(ACCOUNT_MEDIA_DIRECTORY),
    )
}

fn hero_mirror_filename(name: &str, species: &str, class: &str) -> String {
    let key = format!(
        "{}|{}|{}",
        name.trim().to_ascii_lowercase(),
        species.trim().to_ascii_lowercase(),
        class.trim().to_ascii_lowercase()
    );
    let digest = hex_digits(&Sha256::digest(key.as_bytes()));
    format!("hero-{}.json", &digest[..24])
}

fn is_safe_media_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn hero_media_files(portrait: Option<&str>, pack: &HeroPack) -> Vec<String> {
    let mut files = Vec::new();
    let mut push = |candidate: Option<&str>| {
        if let Some(name) = candidate
            && is_safe_media_filename(name)
            && !files.iter().any(|seen| seen == name)
        {
            files.push(name.to_owned());
        }
    };
    push(portrait);
    for item in PackItem::ALL {
        push(pack.get(item).picture());
    }
    files
}

fn copy_media_if_needed(src_dir: &Path, dst_dir: &Path, file_name: &str) {
    if !is_safe_media_filename(file_name) {
        return;
    }
    let src = src_dir.join(file_name);
    let Ok(src_meta) = std::fs::metadata(&src) else {
        return;
    };
    if !src_meta.is_file() {
        return;
    }
    let dst = dst_dir.join(file_name);
    if let Ok(dst_meta) = std::fs::metadata(&dst)
        && dst_meta.is_file()
        && dst_meta.len() == src_meta.len()
    {
        return;
    }
    if let Ok(bytes) = std::fs::read(&src) {
        let _ = crate::atomic_file::write_atomically(dst_dir, file_name, &bytes);
    }
}

/// Best-effort atomic mirror of signed-in account heroes and their portrait/pack media into
/// `<playground_root>/accounts/<sanitized_account_id>/{heroes,media}/`. Blocking.
pub(crate) fn mirror_account_heroes(players_dir: &Path, heroes: &[HeroRecord]) {
    if heroes.is_empty() {
        return;
    }
    let root = playground_root_from_players_dir(players_dir);
    let session_media = root.join(PLAYGROUND_MEDIA_DIRECTORY);
    for hero in heroes {
        let Some(mirror) = AccountHeroMirror::from_record(hero) else {
            continue;
        };
        let Some(heroes_dir) = account_heroes_dir(&root, &mirror.account_id) else {
            continue;
        };
        let file_name = hero_mirror_filename(&mirror.name, &mirror.species, &mirror.class);
        if let Ok(bytes) = serde_json::to_vec_pretty(&mirror) {
            let _ = crate::atomic_file::write_atomically(&heroes_dir, &file_name, &bytes);
        }
        if let Some(media_dir) = account_media_dir(&root, &mirror.account_id) {
            for media in hero_media_files(mirror.portrait.as_deref(), &mirror.pack) {
                copy_media_if_needed(&session_media, &media_dir, &media);
            }
        }
    }
}

/// Best-effort removal of a renamed or deleted hero's mirror file from the shared account folder.
/// Blocking.
pub(crate) fn remove_account_hero_mirror(
    players_dir: &Path,
    account_id: &str,
    name: &str,
    species: &str,
    class: &str,
) {
    let root = playground_root_from_players_dir(players_dir);
    let Some(heroes_dir) = account_heroes_dir(&root, account_id) else {
        return;
    };
    let path = heroes_dir.join(hero_mirror_filename(name, species, class));
    let _ = std::fs::remove_file(path);
}

/// Loads all mirrored heroes for `account_id` from `<playground_root>/accounts/<id>/heroes/` and
/// copies any missing portrait/head/ref PNGs into `<playground_root>/media/` so signed media URLs
/// work immediately in the current session. Blocking.
pub(crate) fn load_account_hero_mirrors(
    players_dir: &Path,
    account_id: &str,
) -> Vec<AccountHeroMirror> {
    let root = playground_root_from_players_dir(players_dir);
    let Some(heroes_dir) = account_heroes_dir(&root, account_id) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&heroes_dir) else {
        return Vec::new();
    };
    let account_media = account_media_dir(&root, account_id);
    let session_media = root.join(PLAYGROUND_MEDIA_DIRECTORY);
    let mut loaded = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension() != Some(OsStr::new("json")) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(mirror) = serde_json::from_slice::<AccountHeroMirror>(&bytes) else {
            continue;
        };
        if mirror.account_id.trim() != account_id.trim() {
            continue;
        }
        if let Some(media_dir) = &account_media {
            for media in hero_media_files(mirror.portrait.as_deref(), &mirror.pack) {
                copy_media_if_needed(media_dir, &session_media, &media);
            }
        }
        loaded.push(mirror);
    }
    loaded.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.species.cmp(&right.species))
            .then_with(|| left.class.cmp(&right.class))
    });
    loaded
}
