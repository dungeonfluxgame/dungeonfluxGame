//! A character owns one tailored copy of each cut. Only the selected pieces
//! reach the solver, in its existing layer order.
use super::{FabricPreset, GarmentKind, GarmentSpec, srgb_to_linear};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cut {
    Classic,
    Scout,
    Duelist,
    Warden,
    Ranger,
    Oracle,
}

impl Cut {
    pub const COATS: [Self; 4] = [Self::Classic, Self::Scout, Self::Duelist, Self::Warden];
    pub const CLOAKS: [Self; 3] = [Self::Classic, Self::Ranger, Self::Oracle];

    pub fn label(self, slot: GarmentKind) -> &'static str {
        match self {
            Self::Classic => slot.label(),
            Self::Scout => "Scout Jacket",
            Self::Duelist => "Duelist Coat",
            Self::Warden => "Warden Surcoat",
            Self::Ranger => "Ranger Cloak",
            Self::Oracle => "Oracle Cloak",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wardrobe {
    pub worn: [GarmentSpec; 5],
    spare: [GarmentSpec; 5],
}

impl Default for Wardrobe {
    fn default() -> Self {
        use FabricPreset::{Brocade, Leather, Linen, Silk, Wool};
        use GarmentKind::{Cape, Tabard};
        let piece = |kind, cut, fabric, colour, trim| GarmentSpec {
            kind,
            cut,
            enabled: false,
            fabric,
            colour: srgb_to_linear(colour),
            trim_colour: srgb_to_linear(trim),
            surface: [1.0; 4],
            length_scale: 1.0,
            width_scale: 1.0,
        };
        let brass = [0.75, 0.53, 0.28];
        let silver = [0.77, 0.82, 0.85];
        Self {
            worn: GarmentSpec::default_wardrobe(),
            spare: [
                piece(Tabard, Cut::Scout, Leather, [0.45, 0.24, 0.12], brass),
                piece(Tabard, Cut::Duelist, Silk, [0.12, 0.26, 0.39], silver),
                piece(
                    Tabard,
                    Cut::Warden,
                    Linen,
                    [0.78, 0.68, 0.47],
                    [0.45, 0.07, 0.11],
                ),
                piece(Cape, Cut::Ranger, Wool, [0.15, 0.30, 0.21], brass),
                piece(
                    Cape,
                    Cut::Oracle,
                    Brocade,
                    [0.27, 0.12, 0.39],
                    [0.89, 0.68, 0.31],
                ),
            ],
        }
    }
}

impl Wardrobe {
    /// Reserve room at the shoulder blades only for layers that reach
    /// the sling. A belt sash still simulates, but leaves the back bare.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn covers_back(&self) -> bool {
        self.worn.iter().any(|g| {
            g.enabled
                && matches!(
                    g.kind,
                    GarmentKind::Cape | GarmentKind::Tabard | GarmentKind::Mantle
                )
        })
    }

    pub fn equip(&mut self, slot: usize, selected: Option<Cut>) {
        let item = &mut self.worn[slot];
        if let Some(cut) = selected
            && item.cut != cut
        {
            let Some(next) = self
                .spare
                .iter_mut()
                .find(|s| s.kind == item.kind && s.cut == cut)
            else {
                return;
            };
            item.enabled = false;
            std::mem::swap(item, next);
        }
        item.enabled = selected.is_some();
    }

    /// Reject corrupt storage rather than letting it change the contact order,
    /// hide a cut, or pass unbounded material and geometry values to the GPU.
    pub fn restore(json: &str) -> Option<Self> {
        let set: Self = serde_json::from_str(json).ok()?;
        for (item, kind) in set.worn.iter().zip(GarmentKind::ALL) {
            if item.kind != kind {
                return None;
            }
        }
        let all = || set.worn.iter().chain(&set.spare);
        for (kind, cuts) in [
            (GarmentKind::Tabard, Cut::COATS.as_slice()),
            (GarmentKind::Cape, Cut::CLOAKS.as_slice()),
        ] {
            for &cut in cuts {
                all().find(|s| s.kind == kind && s.cut == cut)?;
            }
        }
        for item in all() {
            let [scale, relief, sheen, trim] = item.surface;
            if !(0.6..=1.4).contains(&item.length_scale)
                || !(0.7..=1.35).contains(&item.width_scale)
                || !(0.4..=3.0).contains(&scale)
                || !(0.0..=2.5).contains(&relief)
                || !(0.0..=2.5).contains(&sheen)
                || !(0.0..=1.5).contains(&trim)
                || !item
                    .colour
                    .iter()
                    .chain(&item.trim_colour)
                    .all(|x| (0.0..=1.0).contains(x))
                || (!matches!(item.kind, GarmentKind::Tabard | GarmentKind::Cape)
                    && item.cut != Cut::Classic)
            {
                return None;
            }
        }
        Some(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloth_mesh::{BodyRigFrame, ClothSimMesh};

    #[test]
    fn only_cloth_across_the_shoulders_moves_the_sling() {
        let mut w = Wardrobe::default();
        for g in &mut w.worn {
            g.enabled = false;
        }
        for (i, kind) in GarmentKind::ALL.into_iter().enumerate() {
            w.worn[i].enabled = true;
            assert_eq!(
                w.covers_back(),
                !matches!(kind, GarmentKind::Scarf | GarmentKind::Sash)
            );
            w.worn[i].enabled = false;
        }
        assert!(!w.covers_back());
    }

    #[test]
    fn tailoring_survives_swaps_removal_and_restore_without_changing_other_characters() {
        let mut first = Wardrobe::default();
        let second = Wardrobe::default();
        first.equip(3, Some(Cut::Scout));
        first.worn[3].length_scale = 1.2;
        first.equip(3, Some(Cut::Duelist));
        first.equip(0, Some(Cut::Oracle));
        first.equip(3, None);
        let mut loaded = Wardrobe::restore(&serde_json::to_string(&first).unwrap()).unwrap();
        assert!(!loaded.worn[3].enabled);
        assert_eq!(loaded.worn[0].cut, Cut::Oracle);
        loaded.equip(3, Some(Cut::Scout));
        assert_eq!(loaded.worn[3].length_scale, 1.2);
        assert_eq!(loaded.worn[3].fabric, FabricPreset::Leather);
        assert_eq!(second.worn, GarmentSpec::default_wardrobe());
        loaded.worn[3].width_scale = 42.0;
        assert!(Wardrobe::restore(&serde_json::to_string(&loaded).unwrap()).is_none());
    }

    #[test]
    fn outerwear_changes_the_cut_and_holds_shoulders_while_hems_move() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut set = Wardrobe::default();
        for (slot, cuts) in [(3, Cut::COATS.as_slice()), (0, Cut::CLOAKS.as_slice())] {
            let mut previous = Vec::new();
            for &cut in cuts {
                set.equip(slot, Some(cut));
                let mesh = ClothSimMesh::build(&[set.worn[slot]], &rig).unwrap();
                assert!(mesh.mesh_geom.iter().all(|x| x.is_finite()));
                let pts = mesh.evaluate_pin_targets(&rig, 0.012, 0.018);
                assert!(
                    !previous.contains(&pts),
                    "{cut:?} repeated another silhouette"
                );
                if cut != Cut::Classic {
                    assert!(pts.iter().any(|p| p[3] == 0.0 && p[1] > rig.chest[1]));
                    assert!(pts.iter().any(|p| p[3].abs() > 0.015));
                }
                previous.push(pts);
            }
        }
    }
}
