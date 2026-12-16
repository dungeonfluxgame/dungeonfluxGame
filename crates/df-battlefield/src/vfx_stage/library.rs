use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use super::VfxStage;
use super::gpu::{bind, sprite_array, write_layer};
use crate::fetch;
use crate::sprites::Facing;
use crate::vfx::{MAX_FAMILIES, Shader, VfxManifest};
use crate::wire::{CombatantView, CreatureSize, VFX_MANIFEST_FILE, vfx_file_address};

/// The most static sprite pictures the array holds.
const MOST_SPRITES: usize = 64;
/// Extra texture array layers reserved for runtime custom hero & NPC standee cutouts (`ALPHA-153`).
const DYNAMIC_STANDEE_SLOTS: u32 = 16;

pub(super) type PendingStandee = (String, Option<Vec<u8>>);

pub(super) enum DynamicStandeeSlot {
    Loading,
    Ready { layer: u32 },
    Failed,
}

/// The effect library as loaded: the manifest and each sprite's decoded picture.
pub struct Library {
    pub manifest: VfxManifest,
    /// Each art id with its RGBA8 picture, `layer_px` in size.
    pub pictures: Vec<(String, Vec<u8>)>,
}

/// Reads the effect library from the host: the manifest, then every picture it names.
pub async fn load_library() -> Result<Library, String> {
    let manifest: VfxManifest = fetch::json(&vfx_file_address(VFX_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    let [width, height] = manifest.sprites.layer_px;
    let mut pictures = Vec::new();
    for (id, art) in manifest.sprites.art.iter().take(MOST_SPRITES) {
        let bytes = fetch::bytes(&vfx_file_address(&art.file))
            .await
            .map_err(|error| error.to_string())?;
        let picture = countersplat_assets::sog::decode_stream("figure_sprite", &bytes)
            .map_err(|error| format!("sprite {id} ({}): {error}", art.file))?;
        if (picture.width, picture.height) != (width, height) {
            return Err(format!(
                "sprite {id} ({}) is {}x{}, not {width}x{height}",
                art.file, picture.width, picture.height
            ));
        }
        pictures.push((id.clone(), picture.rgba));
    }
    Ok(Library { manifest, pictures })
}

impl VfxStage {
    /// The loaded effect library's manifest.
    pub fn library(&self) -> Option<&VfxManifest> {
        self.library.as_ref()
    }

    /// Takes the loaded effect library: its family table and its sprites, in one array.
    pub fn set_library(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, library: Library) {
        let manifest = library.manifest;
        self.set_palette(&manifest);
        self.set_sprites(device, queue, manifest, library.pictures);
    }

    /// The creator draws procedural effects without allocating battle sprite sheets.
    pub fn set_palette(&mut self, manifest: &VfxManifest) {
        self.families.clear();
        self.tints.fill([0.0; 3]);
        let mut table = vec![0_u8; MAX_FAMILIES * 32];
        for (index, id) in manifest.family_order().into_iter().enumerate() {
            let family = &manifest.families[id];
            self.tints[index] = crate::atmosphere::spill::tint(family);
            let floats = [
                family.core[0],
                family.core[1],
                family.core[2],
                family.shader.index() as f32,
                family.edge[0],
                family.edge[1],
                family.edge[2],
                family.shade,
            ];
            for (slot, value) in floats.iter().enumerate() {
                let at = index * 32 + slot * 4;
                table[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            self.families.insert(id.to_owned(), index as u32);
        }
        self.family_table = table;
    }

    fn set_sprites(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        manifest: VfxManifest,
        pictures: Vec<(String, Vec<u8>)>,
    ) {
        let size = manifest.sprites.layer_px;
        let static_count = pictures.len() as u32;
        let texture = sprite_array(
            device,
            size,
            static_count.saturating_add(DYNAMIC_STANDEE_SLOTS),
        );
        self.layers.clear();
        for (layer, (id, rgba)) in pictures.iter().enumerate() {
            write_layer(queue, &texture, size, layer as u32, rgba);
            self.layers.insert(id.clone(), layer as u32);
        }
        self.bind_group = bind(device, &self.layout, &self.uniform, &texture, &self.sampler);
        self.sprite_texture = Some(texture);
        self.layer_px = size;
        self.static_layer_count = static_count;
        self.dynamic_layers_used = 0;
        self.dynamic_standees.clear();
        self.pending_standees.borrow_mut().clear();
        self.library = Some(manifest);
    }

    /// Uploads any decoded custom standee PNGs into reserved GPU texture-array layers and starts
    /// background fetches for any newly seen `CombatantVisual::standee_url` (`ALPHA-153`).
    pub fn ensure_standees(&mut self, queue: &wgpu::Queue, combatants: &[CombatantView]) {
        let Some(texture) = self.sprite_texture.as_ref() else {
            return;
        };
        let expected_bytes = (self.layer_px[0] as usize)
            .saturating_mul(self.layer_px[1] as usize)
            .saturating_mul(4);
        let ready: Vec<(String, Option<Vec<u8>>)> =
            std::mem::take(&mut *self.pending_standees.borrow_mut());
        for (url, decoded) in ready {
            match decoded {
                Some(rgba)
                    if rgba.len() == expected_bytes
                        && self.dynamic_layers_used < DYNAMIC_STANDEE_SLOTS =>
                {
                    let layer = self.static_layer_count + self.dynamic_layers_used;
                    self.dynamic_layers_used += 1;
                    write_layer(queue, texture, self.layer_px, layer, &rgba);
                    self.dynamic_standees
                        .insert(url, DynamicStandeeSlot::Ready { layer });
                }
                _ => {
                    self.dynamic_standees
                        .insert(url, DynamicStandeeSlot::Failed);
                }
            }
        }
        let [width, height] = self.layer_px;
        for combatant in combatants {
            let Some(url) = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.standee_url.as_deref())
                .filter(|url| url.starts_with('/'))
            else {
                continue;
            };
            if self.dynamic_standees.contains_key(url) {
                continue;
            }
            if self.dynamic_layers_used >= DYNAMIC_STANDEE_SLOTS {
                continue;
            }
            let owned_url = url.to_owned();
            self.dynamic_standees
                .insert(owned_url.clone(), DynamicStandeeSlot::Loading);
            let pending = Rc::clone(&self.pending_standees);
            spawn_local(async move {
                let mut fetched = None;
                for next_delay in [Some(300_u32), Some(900), None] {
                    match fetch::bytes(&owned_url).await {
                        Ok(bytes) => {
                            fetched = Some(bytes);
                            break;
                        }
                        Err(error)
                            if let Some(delay_ms) = next_delay
                                && error.is_transient()
                                && let Some(window) = web_sys::window() =>
                        {
                            crate::app::sleep_ms(&window, delay_ms).await;
                        }
                        Err(_) => break,
                    }
                }
                let rgba = match fetched {
                    Some(bytes) => decode_standee_rgba(&bytes, width, height).await.ok(),
                    None => None,
                };
                pending.borrow_mut().push((owned_url, rgba));
            });
        }
    }

    /// Whether combatant `id` has a sprite (custom standee or manifest art).
    pub fn has_art_for(
        &self,
        id: &str,
        kind: &str,
        size: CreatureSize,
        standee_url: Option<&str>,
        has_custom_visual: bool,
    ) -> bool {
        self.art_layer_for(id, kind, size, standee_url, has_custom_visual)
            .is_some()
    }

    /// The art id of combatant `id` of `kind` and `size` (`sprites::SpriteManifest::art_for`),
    /// once the library is loaded.
    pub fn art_id(&self, id: &str, kind: &str, size: CreatureSize) -> Option<&str> {
        self.library.as_ref()?.sprites.art_for(id, kind, size)
    }

    pub(super) fn art_layer_for(
        &self,
        id: &str,
        kind: &str,
        size: CreatureSize,
        standee_url: Option<&str>,
        has_custom_visual: bool,
    ) -> Option<(u32, Facing, bool)> {
        if let Some(url) = standee_url
            && let Some(DynamicStandeeSlot::Ready { layer }) = self.dynamic_standees.get(url)
        {
            return Some((*layer, Facing::Front, false));
        }
        let sprites = &self.library.as_ref()?.sprites;
        let art_id = if has_custom_visual {
            sprites.art_for_fallback(kind, size)?
        } else {
            sprites.art_for(id, kind, size)?
        };
        let layer = *self.layers.get(art_id)?;
        let art = sprites.art.get(art_id)?;
        Some((layer, art.faces, art.silhouette))
    }

    /// Whether hits in `family` rumble (thunder and force).
    pub fn rumbles(&self, family: u32) -> bool {
        let Some(manifest) = &self.library else {
            return false;
        };
        manifest
            .family_order()
            .get(family as usize)
            .and_then(|id| manifest.families.get(*id))
            .is_some_and(|family| matches!(family.shader, Shader::Thunder | Shader::Force))
    }

    /// Family `index`'s hottest colour (linear RGB), once the library is loaded.
    pub fn family_colour(&self, index: u32) -> Option<[f32; 3]> {
        let manifest = self.library.as_ref()?;
        let id = manifest.family_order().get(index as usize).copied()?;
        Some(manifest.families.get(id)?.core)
    }

    /// The index of family `id`, else the first family.
    pub(crate) fn family(&self, id: &str) -> u32 {
        self.families.get(id).copied().unwrap_or(0)
    }
}

/// Decodes PNG or WebP standee bytes into straight RGBA8 pixels sized `width x height` via the
/// browser's `ImageBitmap` + `OffscreenCanvas` pipeline.
async fn decode_standee_rgba(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let window = web_sys::window().ok_or_else(|| "no window".to_owned())?;
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array.into());
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)
        .map_err(|_| "standee blob failed".to_owned())?;
    let bitmap_promise = window
        .create_image_bitmap_with_blob(&blob)
        .map_err(|_| "createImageBitmap failed".to_owned())?;
    let bitmap_js = JsFuture::from(bitmap_promise)
        .await
        .map_err(|_| "standee decode failed".to_owned())?;
    let bitmap: web_sys::ImageBitmap = bitmap_js
        .dyn_into()
        .map_err(|_| "standee bitmap cast failed".to_owned())?;
    let canvas = web_sys::OffscreenCanvas::new(width, height)
        .map_err(|_| "OffscreenCanvas failed".to_owned())?;
    let ctx_js = canvas
        .get_context("2d")
        .map_err(|_| "OffscreenCanvas 2d failed".to_owned())?
        .ok_or_else(|| "no 2d context".to_owned())?;
    let ctx: web_sys::OffscreenCanvasRenderingContext2d = ctx_js
        .dyn_into()
        .map_err(|_| "2d context cast failed".to_owned())?;
    ctx.clear_rect(0.0, 0.0, f64::from(width), f64::from(height));
    let draw_ok = ctx
        .draw_image_with_image_bitmap_and_dw_and_dh(
            &bitmap,
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        )
        .is_ok();
    bitmap.close();
    if !draw_ok {
        return Err("drawImage failed".to_owned());
    }
    let data = ctx
        .get_image_data(0.0, 0.0, f64::from(width), f64::from(height))
        .map_err(|_| "getImageData failed".to_owned())?;
    Ok(data.data().0)
}
