//! Asynchronous manifest, GLB character, starter weapon, and motion-database loading for
//! [`super::ModelStage`].

use std::collections::BTreeMap;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;

use df_rig::{Conventions, RigProfile, RiggedModel, RigidMesh, StandardClip};

use crate::animator::{Footing, failure_entry, footing, load_entry};
use crate::fetch;
use crate::figures::heights;
use crate::models::{CharacterEntry, ModelManifest, MotionDriver, custom_model_height_m};
use crate::motion_driver::{MotionFetch, MotionLibrary};
use crate::weapons::WeaponManifest;
use crate::wire::{
    CreatureSize, MODELS_MANIFEST_FILE, WEAPON_MANIFEST_FILE, model_file_address,
    weapon_file_address,
};

use super::lighting::PipelineCheck;
use super::materials::{bend_bow_mesh, decode, decode_pbr_material, widen_scimitar_mesh};
use super::{ModelStage, Slot, WeaponSlot};

/// Prefix separating dynamic per-hero `.glb` URLs from built-in manifest character ids.
pub(super) const CUSTOM_MODEL_KEY_PREFIX: &str = "url:";
/// Default bone convention used for custom hero `.glb` models rigged via Meshy Mixamo.
const CUSTOM_MODEL_CONVENTION: &str = "mixamo";

pub(super) fn custom_model_key(url: &str) -> String {
    format!("{CUSTOM_MODEL_KEY_PREFIX}{url}")
}

/// What every character shares: the manifest, the bone conventions and the standard clips.
pub(super) struct Shared {
    pub(super) manifest: ModelManifest,
    pub(super) conventions: Conventions,
    pub(super) clips: BTreeMap<String, StandardClip>,
}

/// A character read and decoded, not yet on the GPU.
pub(super) struct Decoded {
    pub(super) model: RiggedModel,
    pub(super) profile: RigProfile,
    /// The bone names its hands are measured by (`weapon_hold::FigureHands`).
    pub(super) convention: df_rig::Convention,
    /// Its base colour, RGBA8, and its size.
    pub(super) picture: Option<(Vec<u8>, [u32; 2])>,
    /// Its normal map and metallic-roughness picture, RGBA8 at one size.
    pub(super) material: Option<(Vec<u8>, Vec<u8>, [u32; 2])>,
    pub(super) footing: Footing,
}

/// A rigid weapon `.glb` read and decoded, not yet on the GPU.
pub(super) struct DecodedWeapon {
    pub(super) mesh: RigidMesh,
    pub(super) picture: Option<(Vec<u8>, [u32; 2])>,
    pub(super) material: Option<(Vec<u8>, Vec<u8>, [u32; 2])>,
}

/// Loads finished since the last frame.
#[derive(Default)]
pub(super) struct Inbox {
    /// Whether the browser accepted the figures' shader and pipeline, or why not.
    pub(super) pipeline: Option<Result<(), String>>,
    /// Whether it accepted the anti-aliasing pipelines (`AaPipelines`), or why not.
    pub(super) aa_pipelines: Option<Result<(), String>>,
    pub(super) shared: Option<Result<Shared, String>>,
    /// Optional weapon library manifest (`assets/battle/weapons/manifest.json`).
    pub(super) weapon_manifest: Option<Result<WeaponManifest, String>>,
    /// Each character with its load, or why it failed, and how long it took.
    pub(super) characters: Vec<(String, Result<Decoded, String>, f64)>,
    /// Each starter weapon mesh with its load, or why it failed, and how long it took.
    pub(super) weapons: Vec<(String, Result<DecodedWeapon, String>, f64)>,
    /// The motion database's index file, or why it failed.
    pub(super) motion_index: Option<Result<Vec<u8>, String>>,
    /// Each fetched clip file of the motion database by its record id, or why it failed.
    pub(super) motion_clips: Vec<(String, Result<Vec<u8>, String>)>,
}

impl ModelStage {
    /// A battle figure has art `art`: its character's model is loaded, once the manifest is.
    pub fn want(&mut self, art: &str) {
        if self.wanted.insert(art.to_owned()) {
            self.request();
        }
    }

    /// A battle figure carries a custom Mixamo-rigged `.glb` at `url`: fetches and rigs it once
    /// the shared conventions table is ready, standing it at its species' height, else its own
    /// authored height (`models::custom_model_height_m`).
    pub fn want_custom_model(&mut self, url: &str, species_id: Option<&str>, size: CreatureSize) {
        let species_m = species_id.and_then(|species| heights().species_m(species, size));
        let is_new = !self.wanted_custom.contains_key(url);
        self.wanted_custom.insert(url.to_owned(), (species_m, size));
        if is_new {
            self.request();
        }
    }

    /// Starts loading each wanted built-in character and custom hero `.glb` not yet asked for.
    fn request(&mut self) {
        let Some(shared) = &self.shared else {
            return;
        };
        for art in &self.wanted {
            let Some(character) = shared.manifest.character_for_art(art) else {
                continue;
            };
            if self.characters.contains_key(character) {
                continue;
            }
            let Some(entry) = shared.manifest.characters.get(character).cloned() else {
                continue;
            };
            self.characters.insert(character.to_owned(), Slot::Loading);
            let convention = shared.conventions.get(&entry.convention).cloned();
            let inbox = Rc::clone(&self.inbox);
            let character = character.to_owned();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = match convention {
                    Ok(convention) => {
                        let address = model_file_address(&entry.model);
                        load_glb(&address, &convention).await
                    }
                    Err(error) => Err(error.to_string()),
                };
                let load_ms = clock_ms() - started_ms;
                inbox
                    .borrow_mut()
                    .characters
                    .push((character, loaded, load_ms));
            });
        }
        for url in self.wanted_custom.keys() {
            let key = custom_model_key(url);
            if self.characters.contains_key(&key) {
                continue;
            }
            self.characters.insert(key.clone(), Slot::Loading);
            let convention = shared.conventions.get(CUSTOM_MODEL_CONVENTION).cloned();
            let inbox = Rc::clone(&self.inbox);
            let address = url.clone();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = match convention {
                    Ok(convention) => load_glb(&address, &convention).await,
                    Err(error) => Err(error.to_string()),
                };
                let load_ms = clock_ms() - started_ms;
                inbox.borrow_mut().characters.push((key, loaded, load_ms));
            });
        }
    }

    /// Takes the motion database's index and the clip files fetched since the last frame.
    fn receive_motions(&mut self, now_ms: f64) {
        let (index, clips) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                inbox.motion_index.take(),
                std::mem::take(&mut inbox.motion_clips),
            )
        };
        match index.map(|index| index.and_then(|json| MotionLibrary::from_index(&json))) {
            Some(Ok(library)) => {
                self.request_motions(library.startup_files());
                self.motions = Some(library);
            }
            Some(Err(error)) => self.log.push(failure_entry("motions", &error, now_ms)),
            None => {}
        }
        for (id, clip) in clips {
            let taken = clip.and_then(|clip| match &mut self.motions {
                Some(library) => library.insert(&id, &clip),
                None => Ok(()),
            });
            if let Err(error) = taken {
                self.log
                    .push(failure_entry(&format!("motion:{id}"), &error, now_ms));
            }
        }
    }

    /// Fetches the database clip `files` not asked for yet.
    pub(super) fn request_motions(&mut self, files: Vec<MotionFetch>) {
        for file in files {
            if !self.motion_requests.insert(file.id.clone()) {
                continue;
            }
            let address = model_file_address(&file.file);
            let inbox = Rc::clone(&self.inbox);
            spawn_local(async move {
                let clip = fetch::bytes(&address)
                    .await
                    .map_err(|error| error.to_string());
                inbox.borrow_mut().motion_clips.push((file.id, clip));
            });
        }
    }

    /// Takes the loads finished since the last frame at `now_ms`, putting characters and starter
    /// weapons on the GPU.
    pub fn receive(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, now_ms: f64) {
        let (pipeline, aa_pipelines, shared, weapon_manifest, characters, weapons) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                inbox.pipeline.take(),
                inbox.aa_pipelines.take(),
                inbox.shared.take(),
                inbox.weapon_manifest.take(),
                std::mem::take(&mut inbox.characters),
                std::mem::take(&mut inbox.weapons),
            )
        };
        self.receive_motions(now_ms);
        match aa_pipelines {
            Some(Ok(())) => self.aa_check = PipelineCheck::Valid,
            Some(Err(error)) => {
                self.aa_check = PipelineCheck::Invalid;
                self.log.push(failure_entry("aa", &error, now_ms));
            }
            None => {}
        }
        match pipeline {
            Some(Ok(())) => self.pipeline_check = PipelineCheck::Valid,
            Some(Err(error)) => {
                self.pipeline_check = PipelineCheck::Invalid;
                self.log.push(failure_entry("pipeline", &error, now_ms));
            }
            None => {}
        }
        match shared {
            Some(Ok(shared)) => {
                // The motion engine's index is fetched once; its clips as figures need them.
                if let Some(motions) = &shared.manifest.motions
                    && motions.driver == MotionDriver::Engine
                {
                    let address = model_file_address(&motions.index);
                    let inbox = Rc::clone(&self.inbox);
                    spawn_local(async move {
                        let index = fetch::bytes(&address)
                            .await
                            .map_err(|error| error.to_string());
                        inbox.borrow_mut().motion_index = Some(index);
                    });
                }
                self.shared = Some(shared);
                self.request();
            }
            Some(Err(error)) => self.log.push(failure_entry("manifest", &error, now_ms)),
            None => {}
        }
        match weapon_manifest {
            Some(Ok(manifest)) => {
                self.weapon_manifest = Some(manifest);
                self.request_weapons();
            }
            Some(Err(error)) => {
                self.log
                    .push(failure_entry("weapons_manifest", &error, now_ms));
            }
            None => {}
        }
        for (mesh_id, loaded, load_ms) in weapons {
            let slot = match loaded {
                Ok(mut decoded) => {
                    if let Some(entry) = self
                        .weapon_manifest
                        .as_ref()
                        .and_then(|m| m.meshes.get(&mesh_id))
                        && entry.meta.class == df_rig::WeaponClass::Bow
                    {
                        bend_bow_mesh(
                            &mut decoded.mesh,
                            entry.meta.length_m,
                            entry.girth.unwrap_or([1.; 2]),
                        );
                    }
                    if mesh_id == "scimitar" {
                        widen_scimitar_mesh(&mut decoded.mesh);
                    }
                    self.log
                        .push(load_entry(&format!("weapon:{mesh_id}"), 1, now_ms, load_ms));
                    let edge = self
                        .weapon_manifest
                        .as_ref()
                        .and_then(|m| m.meshes.get(&mesh_id))
                        .and_then(|entry| {
                            crate::weapons::haft_edge(&entry.meta, &decoded.mesh.positions)
                        });
                    WeaponSlot::Ready(Box::new(self.upload_weapon(device, queue, decoded, edge)))
                }
                Err(error) => {
                    self.log
                        .push(failure_entry(&format!("weapon:{mesh_id}"), &error, now_ms));
                    WeaponSlot::Failed
                }
            };
            self.weapons.insert(mesh_id, slot);
        }
        for (character, loaded, load_ms) in characters {
            let slot = match (loaded, &self.shared) {
                (Ok(decoded), Some(shared)) => {
                    let height_m =
                        if let Some(url) = character.strip_prefix(CUSTOM_MODEL_KEY_PREFIX) {
                            self.wanted_custom.get(url).map_or(
                                decoded.footing.height,
                                |&(species_m, size)| {
                                    custom_model_height_m(
                                        species_m,
                                        size,
                                        heights().size_m(size),
                                        decoded.footing.height,
                                    )
                                },
                            )
                        } else {
                            shared
                                .manifest
                                .characters
                                .get(&character)
                                .and_then(CharacterEntry::height_m)
                                .unwrap_or(decoded.footing.height)
                        };
                    self.log.push(load_entry(
                        &character,
                        decoded.profile.matched_bones(),
                        now_ms,
                        load_ms,
                    ));
                    Slot::Ready(Box::new(self.upload(device, queue, decoded, height_m)))
                }
                (Ok(_), None) => Slot::Failed,
                (Err(error), _) => {
                    self.log.push(failure_entry(&character, &error, now_ms));
                    Slot::Failed
                }
            };
            self.characters.insert(character, slot);
        }
    }

    /// Selects whether to stream High-Poly hero weapon GLBs (`high/<id>.glb`, ~48k tris / 2K PBR)
    /// when listed in the manifest, or Low-Poly battle LODs (`<id>.glb`, ~5.5k tris / 1K PBR).
    pub fn set_prefer_high_poly_weapons(&mut self, prefer_high: bool) {
        if self.prefer_high_poly_weapons == prefer_high {
            return;
        }
        self.prefer_high_poly_weapons = prefer_high;
        self.weapons.clear();
        self.request_weapons();
    }

    /// Starts loading every wanted starter weapon mesh listed in [`Self::weapon_manifest`].
    pub(super) fn request_weapons(&mut self) {
        let Some(manifest) = &self.weapon_manifest else {
            return;
        };
        for mesh_id in &self.wanted_weapons {
            if self.weapons.contains_key(mesh_id) {
                continue;
            }
            let Some(entry) = manifest.meshes.get(mesh_id) else {
                continue;
            };
            self.weapons.insert(mesh_id.clone(), WeaponSlot::Loading);
            let file = if self.prefer_high_poly_weapons {
                entry.high_poly_file.as_deref().unwrap_or(&entry.file)
            } else {
                &entry.file
            };
            let address = weapon_file_address(file);
            let inbox = Rc::clone(&self.inbox);
            let id = mesh_id.clone();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = load_weapon_glb(&address).await;
                let load_ms = clock_ms() - started_ms;
                inbox.borrow_mut().weapons.push((id, loaded, load_ms));
            });
        }
    }
}

pub(super) fn clock_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |clock| clock.now())
}

/// Reads the manifest, the conventions it names and every standard clip.
pub(super) async fn load_shared(previews: bool) -> Result<Shared, String> {
    let manifest: ModelManifest = fetch::json(&model_file_address(MODELS_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    let conventions = fetch::bytes(&model_file_address(&manifest.skeletons))
        .await
        .map_err(|error| error.to_string())?;
    let conventions = Conventions::from_json(&conventions).map_err(|error| error.to_string())?;
    let mut clips = BTreeMap::new();
    for (id, entry) in &manifest.clips {
        // The creator exposes preview takes. Battle never queues them.
        if !previews && id.starts_with("preview_") {
            continue;
        }
        let json = fetch::bytes(&model_file_address(&entry.file))
            .await
            .map_err(|error| error.to_string())?;
        let clip = StandardClip::from_json(&json).map_err(|error| format!("{id}: {error}"))?;
        clips.insert(id.clone(), clip);
    }
    if let Err(error) = crate::performance::library() {
        web_sys::console::warn_1(&format!("Battle motion database unavailable: {error}").into());
    }
    Ok(Shared {
        manifest,
        conventions,
        clips,
    })
}

/// Reads a rigged `.glb` at same-origin `address`, profiles it by `convention`, repairs its skin
/// weights (`RiggedModel::repair_skin`), and decodes its base colour and material textures.
async fn load_glb(address: &str, convention: &df_rig::Convention) -> Result<Decoded, String> {
    let glb = fetch::bytes(address)
        .await
        .map_err(|error| error.to_string())?;
    let mut model = RiggedModel::from_glb(&glb).map_err(|error| error.to_string())?;
    let profile = RigProfile::new(&model.rig, convention).map_err(|error| error.to_string())?;
    // Auto-rigged weights leak across limbs (an I-pose hand onto its thigh, thigh to thigh):
    // every rig is repaired anatomically before it is skinned on the GPU.
    crate::battle_cast::release_mantle(&mut model, address);
    model.repair_skin(&profile);
    let picture = match &model.mesh.base_colour {
        Some(picture) => Some(decode(picture, None).await?),
        None => None,
    };
    let material = decode_pbr_material(
        model.mesh.normal_map.as_ref(),
        model.mesh.metallic_roughness.as_ref(),
        model.mesh.occlusion_map.as_ref(),
    )
    .await?;
    let footing = footing(&model, &profile);
    Ok(Decoded {
        model,
        profile,
        convention: convention.clone(),
        picture,
        material,
        footing,
    })
}

/// Reads and validates the starter weapon library manifest (`assets/battle/weapons/manifest.json`).
pub(super) async fn load_weapon_manifest() -> Result<WeaponManifest, String> {
    let manifest: WeaponManifest = fetch::json(&weapon_file_address(WEAPON_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

/// Fetches and decodes one normalized rigid weapon `.glb` via `df_rig::RigidMesh::from_glb`.
async fn load_weapon_glb(address: &str) -> Result<DecodedWeapon, String> {
    let glb = fetch::bytes(address)
        .await
        .map_err(|error| error.to_string())?;
    let mesh = RigidMesh::from_glb(&glb).map_err(|error| error.to_string())?;
    let picture = match &mesh.base_colour {
        Some(picture) => Some(decode(picture, None).await?),
        None => None,
    };
    let material = decode_pbr_material(
        mesh.normal_map.as_ref(),
        mesh.metallic_roughness.as_ref(),
        mesh.occlusion_map.as_ref(),
    )
    .await?;
    Ok(DecodedWeapon {
        mesh,
        picture,
        material,
    })
}
