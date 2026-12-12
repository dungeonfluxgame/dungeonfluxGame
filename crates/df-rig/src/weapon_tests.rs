use serde_json::json;

use crate::error::{GlbCause, RigError, WeaponCause};
use crate::glb::pack_glb_chunks;
use crate::math::{Quat, Transform, Vec3};
use crate::rig::{Picture, PictureKind, RigidMesh};
use crate::socket::WeaponSocket;
use crate::weapon::{
    WEAPON_CLASS_COUNT, WeaponClass, WeaponMeta, normalize_weapon_glb, pack_rigid_mesh_glb,
};

struct MeshBuilder {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    fn new() -> Self {
        Self {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
        }
    }

    /// Appends an axis-aligned box spanning `[min_x..max_x, min_y..max_y, min_z..max_z]`.
    fn add_box(&mut self, min: [f32; 3], max: [f32; 3]) {
        let [x0, y0, z0] = min;
        let [x1, y1, z1] = max;
        let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
            (
                [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
                [0.0, 0.0, 1.0],
            ),
            (
                [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
                [0.0, 0.0, -1.0],
            ),
            (
                [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
                [1.0, 0.0, 0.0],
            ),
            (
                [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
                [-1.0, 0.0, 0.0],
            ),
            (
                [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
                [0.0, 1.0, 0.0],
            ),
            (
                [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
                [0.0, -1.0, 0.0],
            ),
        ];
        for (quad, normal) in faces {
            let base = self.positions.len() as u32;
            for corner in quad {
                self.positions.push(corner);
                self.normals.push(normal);
                self.uvs.push([0.5, 0.5]);
            }
            self.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    fn transform_all(&mut self, transform: Transform) {
        let matrix = transform.matrix();
        for pos in &mut self.positions {
            *pos = matrix.transform_point(Vec3::from_array(*pos)).to_array();
        }
        for nrm in &mut self.normals {
            *nrm = transform
                .rotation
                .rotate(Vec3::from_array(*nrm))
                .normalized()
                .unwrap_or(Vec3::UP)
                .to_array();
        }
    }

    fn into_rigid_mesh(self, base_colour: Option<Picture>) -> RigidMesh {
        let count = self.positions.len();
        RigidMesh {
            positions: self.positions,
            normals: self.normals,
            tangents: vec![[0.0, 0.0, 0.0, 1.0]; count],
            uvs: self.uvs,
            indices: self.indices,
            base_colour,
            base_colour_factor: [1.0, 0.9, 0.8, 1.0],
            normal_map: None,
            metallic_roughness: None,
        }
    }
}

fn assert_valid_aligned_glb(bytes: &[u8]) {
    assert!(bytes.len() >= 20);
    assert_eq!(&bytes[0..4], b"glTF");
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2);
    let total = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    assert_eq!(total, bytes.len());
    let mut cursor = 12usize;
    while cursor < bytes.len() {
        let len = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
        assert_eq!(len % 4, 0, "chunk at {cursor} is not 4-byte aligned");
        cursor += 8 + len;
    }
    assert_eq!(cursor, bytes.len());
}

fn bounds(mesh: &RigidMesh) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for pos in &mesh.positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(pos[axis]);
            max[axis] = max[axis].max(pos[axis]);
        }
    }
    (min, max)
}

#[test]
fn weapon_class_closed_keys_match_serde_serialization() {
    assert_eq!(WeaponClass::ALL.len(), WEAPON_CLASS_COUNT);
    for class in WeaponClass::ALL {
        let serialized = serde_json::to_string(&class).expect("serializes");
        assert_eq!(serialized, format!("\"{}\"", class.key()));
        let parsed: WeaponClass = serde_json::from_str(&serialized).expect("deserializes");
        assert_eq!(parsed, class);
        assert_eq!(WeaponClass::from_key(class.key()), Some(class));
        assert!(class.default_length_m() > 0.2);
    }
    assert_eq!(WeaponClass::from_key("laser_cannon"), None);
}

#[test]
fn rigid_mesh_from_glb_flattens_multi_node_hierarchy_and_preserves_textures() {
    let mut bin = Vec::new();
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for p in positions {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let img_offset = bin.len();
    let fake_png = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bin.extend_from_slice(&fake_png);

    let document = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [
            {
                "name": "Parent",
                "translation": [2.0, 0.0, 0.0],
                "scale": [2.0, 2.0, 2.0],
                "children": [1, 2]
            },
            { "name": "ChildA", "mesh": 0 },
            { "name": "ChildB", "translation": [0.0, 3.0, 0.0], "mesh": 0 }
        ],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "material": 0
            }]
        }],
        "materials": [{
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.8, 0.7, 0.6, 1.0],
                "baseColorTexture": { "index": 0 }
            }
        }],
        "textures": [{ "source": 0 }],
        "images": [{ "bufferView": 1, "mimeType": "image/png" }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": 3,
            "type": "VEC3"
        }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": img_offset },
            { "buffer": 0, "byteOffset": img_offset, "byteLength": fake_png.len() }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    let glb = pack_glb_chunks(&document, Some(&bin), &[]).expect("packs");
    let mesh = RigidMesh::from_glb(&glb).expect("parses multi-node rigid mesh");
    assert_eq!(mesh.positions.len(), 6);
    assert_eq!(mesh.indices.len(), 6);
    // ChildA vertex 0 at parent translation (2, 0, 0); ChildB vertex 0 at (2, 6, 0).
    assert!((mesh.positions[0][0] - 2.0).abs() < 1e-5);
    assert!((mesh.positions[3][1] - 6.0).abs() < 1e-5);
    let pic = mesh.base_colour.expect("preserved texture");
    assert_eq!(pic.kind, PictureKind::Png);
    assert_eq!(pic.bytes, fake_png);
}

#[test]
fn upside_down_rotated_off_center_sword_normalizes_to_grip_origin_and_srd_length() {
    let mut b = MeshBuilder::new();
    // Pommel [0.00..0.06], slim grip [0.06..0.22], wide crossguard [0.22..0.26],
    // tapering blade [0.26..1.00].
    b.add_box([-0.025, 0.00, -0.025], [0.025, 0.06, 0.025]);
    b.add_box([-0.014, 0.06, -0.016], [0.014, 0.22, 0.016]);
    b.add_box([-0.018, 0.22, -0.11], [0.018, 0.26, 0.11]);
    b.add_box([-0.008, 0.26, -0.032], [0.008, 0.78, 0.032]);
    b.add_box([-0.005, 0.78, -0.018], [0.005, 0.94, 0.018]);
    b.add_box([-0.003, 0.94, -0.006], [0.003, 1.00, 0.006]);

    // Flip upside down, tilt diagonally, offset far from origin, and scale by 17.5x.
    let nasty = Transform {
        translation: Vec3::new(5.0, -3.5, 2.2),
        rotation: Quat::from_axis_angle(Vec3::new(0.4, 0.2, 0.9), 2.65),
        scale: Vec3::splat(17.5),
    };
    b.transform_all(nasty);

    let fake_jpg = Picture {
        kind: PictureKind::Jpeg,
        bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
    };
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(Some(fake_jpg.clone()))).unwrap();

    let target = 1.04_f32;
    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::OneHandedBlade, target).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);

    let baked = RigidMesh::from_glb(&normalized_glb).expect("reloads baked glb");
    let (min, max) = bounds(&baked);
    let length = max[1] - min[1];
    assert!((length - target).abs() < 1e-3, "length={length}");
    // Grip sits at origin: pommel below 0, long blade above 0.
    assert!(min[1] < -0.08 && min[1] > -0.30, "pommel min_y={}", min[1]);
    assert!(max[1] > 0.72 && max[1] < 0.96, "tip max_y={}", max[1]);
    assert_eq!(meta.primary_grip_m, [0.0, 0.0, 0.0]);
    assert_eq!(meta.default_active_socket, WeaponSocket::RightHand);
    assert_eq!(meta.default_stow_socket, WeaponSocket::LeftHip);
    assert!(meta.blade_base_m.is_some_and(|base| base[1] > 0.02));
    assert!((meta.tip_offset_m[1] - max[1]).abs() < 1e-3);
    assert_eq!(baked.base_colour, Some(fake_jpg));

    // Verify WeaponMeta JSON round-trip.
    let json = serde_json::to_string(&meta).expect("meta serializes");
    let round_trip: WeaponMeta = serde_json::from_str(&json).expect("meta deserializes");
    assert_eq!(round_trip, meta);
}

#[test]
fn rotated_greataxe_places_head_at_plus_y_and_cutting_bit_at_plus_z() {
    let mut b = MeshBuilder::new();
    // Long wooden haft [0.0..1.35] plus heavy asymmetric axe blade protruding strictly toward +Z.
    b.add_box([-0.02, 0.0, -0.02], [0.02, 1.35, 0.02]);
    b.add_box([-0.025, 1.05, 0.02], [0.025, 1.34, 0.28]);
    b.add_box([-0.018, 1.12, -0.09], [0.018, 1.24, -0.02]);

    // Rotate 180 deg around Z (upside down) and 90 deg around X, scale by 0.05x.
    let transform = Transform {
        translation: Vec3::new(-4.0, 1.0, 7.0),
        rotation: Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), std::f32::consts::PI)
            * Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), 1.2),
        scale: Vec3::splat(0.05),
    };
    b.transform_all(transform);
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::TwoHandedHafted, 1.38).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);

    let baked = RigidMesh::from_glb(&normalized_glb).unwrap();
    let (min, max) = bounds(&baked);
    assert!((max[1] - min[1] - 1.38).abs() < 1e-3);
    // Axe bit protrudes cleanly in +Z (not -Z), and head sits in upper +Y half.
    assert!(
        max[2] > min[2].abs() * 1.5,
        "axe bit must point +Z: min_z={}, max_z={}",
        min[2],
        max[2]
    );
    let sec = meta.secondary_grip_m.expect("2H hafted has secondary grip");
    assert!(
        sec < -0.15 && sec > min[1],
        "secondary={sec}, min_y={}",
        min[1]
    );
    assert_eq!(meta.default_stow_socket, WeaponSocket::BackDiagonal);
}

#[test]
fn symmetrical_staff_aligns_along_plus_y_and_centers_grip_on_shaft() {
    let mut b = MeshBuilder::new();
    b.add_box([-0.022, 0.0, -0.022], [0.022, 2.0, 0.022]);
    // Rotate horizontally along X and shift off-center.
    b.transform_all(Transform {
        translation: Vec3::new(1.5, 2.5, -3.0),
        rotation: Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), std::f32::consts::FRAC_PI_2),
        scale: Vec3::splat(3.0),
    });
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::Staff, 1.75).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);
    let baked = RigidMesh::from_glb(&normalized_glb).unwrap();
    let (min, max) = bounds(&baked);
    assert!((max[1] - min[1] - 1.75).abs() < 1e-3);
    // Flat profile tie-breaks near s = 0.52 (mid-upper shaft).
    assert!(
        min[1] < -0.75 && max[1] > 0.70,
        "min={}, max={}",
        min[1],
        max[1]
    );
    assert!(
        meta.secondary_grip_m
            .is_some_and(|y| y < -0.25 && y > min[1])
    );
}

#[test]
fn domed_shield_places_inner_back_face_at_z_zero_and_boss_at_plus_z() {
    let mut b = MeshBuilder::new();
    // Heater shield plate: height 0.80 (Y), width 0.54 (X), thin thickness 0.04 (Z),
    // convex boss on +Z.
    b.add_box([-0.27, -0.40, 0.00], [0.27, 0.40, 0.04]);
    b.add_box([-0.10, -0.10, 0.04], [0.10, 0.10, 0.10]);
    b.transform_all(Transform {
        translation: Vec3::new(-2.0, 4.0, 1.0),
        rotation: Quat::from_axis_angle(Vec3::UP, 2.9)
            * Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), 0.35),
        scale: Vec3::splat(2.5),
    });
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::Shield, 0.76).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);
    let baked = RigidMesh::from_glb(&normalized_glb).unwrap();
    let (min, max) = bounds(&baked);
    assert!((max[1] - min[1] - 0.76).abs() < 1e-3);
    // Inner back face sits flush at z = 0, boss faces +Z.
    assert!(min[2].abs() < 1e-3, "shield back face z_min={}", min[2]);
    assert!(max[2] > 0.05, "shield boss z_max={}", max[2]);
    assert_eq!(meta.default_active_socket, WeaponSocket::LeftForearm);
    assert_eq!(meta.default_stow_socket, WeaponSocket::BackCenter);
}

#[test]
fn curved_bow_places_riser_at_origin_facing_plus_z_and_tips_at_minus_z() {
    let mut b = MeshBuilder::new();
    // Stave segments arching from tips at z = -0.22 forward to riser at z = +0.06.
    let segments = 16usize;
    for i in 0..segments {
        let t0 = i as f32 / segments as f32;
        let t1 = (i + 1) as f32 / segments as f32;
        let tm = 0.5 * (t0 + t1);
        let y0 = -0.80 + 1.60 * t0;
        let y1 = -0.80 + 1.60 * t1;
        let u = (tm - 0.5) * 2.0; // -1 at bottom tip, 0 at riser, +1 at top tip
        let z_center = 0.06 - 0.28 * u * u;
        let half_w = if u.abs() < 0.14 { 0.012 } else { 0.018 };
        b.add_box(
            [-half_w, y0, z_center - 0.014],
            [half_w, y1, z_center + 0.014],
        );
    }
    b.transform_all(Transform {
        translation: Vec3::new(3.0, -1.0, -4.0),
        rotation: Quat::from_axis_angle(Vec3::UP, 2.4)
            * Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), 0.7),
        scale: Vec3::splat(4.0),
    });
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::Bow, 1.68).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);
    let baked = RigidMesh::from_glb(&normalized_glb).unwrap();
    let (min, max) = bounds(&baked);
    assert!((max[1] - min[1] - 1.68).abs() < 1e-3);
    // Riser sits at (0, 0, 0), so both limb tips curve backward into -Z!
    let top = meta.bowstring_top_m.expect("bowstring top");
    let bot = meta.bowstring_bottom_m.expect("bowstring bottom");
    let nock = meta.bowstring_nock_m.expect("bowstring nock");
    assert!(top[1] > 0.65 && bot[1] < -0.65, "top={top:?}, bot={bot:?}");
    assert!(
        top[2] < -0.10 && bot[2] < -0.10,
        "tips must face -Z: top={top:?}, bot={bot:?}"
    );
    assert!(nock[2] < -0.10, "resting nock sits behind riser: {nock:?}");
    assert_eq!(meta.default_active_socket, WeaponSocket::LeftHand);
    assert_eq!(meta.default_stow_socket, WeaponSocket::BackCenter);
}

#[test]
fn crossbow_aligns_barrel_along_plus_z_with_prod_forward() {
    let mut b = MeshBuilder::new();
    // Stock + rail along Z [0.0..0.80], wide horizontal prod near front [0.64..0.72].
    b.add_box([-0.025, -0.04, 0.00], [0.025, 0.04, 0.80]);
    b.add_box([-0.30, 0.00, 0.64], [0.30, 0.03, 0.72]);
    b.transform_all(Transform {
        translation: Vec3::new(1.0, 2.0, -1.0),
        rotation: Quat::from_axis_angle(Vec3::UP, 2.2),
        scale: Vec3::splat(2.0),
    });
    let raw_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    let (normalized_glb, meta) =
        normalize_weapon_glb(&raw_glb, WeaponClass::Crossbow, 0.78).expect("normalizes");
    assert_valid_aligned_glb(&normalized_glb);
    let baked = RigidMesh::from_glb(&normalized_glb).unwrap();
    let (min, max) = bounds(&baked);
    assert!((max[2] - min[2] - 0.78).abs() < 1e-3);
    assert!(
        meta.secondary_grip_m
            .is_some_and(|z| z > 0.05 && z < max[2])
    );
    assert!(meta.tip_offset_m[2] > 0.30);
    assert!(meta.clamp_offhand_ik);
}

#[test]
fn weapon_normalizer_rejects_invalid_target_length_and_malformed_glb() {
    let mut b = MeshBuilder::new();
    b.add_box([0.0, 0.0, 0.0], [0.1, 1.0, 0.1]);
    let valid_glb = pack_rigid_mesh_glb(&b.into_rigid_mesh(None)).unwrap();

    for bad_length in [0.0, -1.0, f32::NAN, f32::INFINITY, 100.0] {
        assert_eq!(
            normalize_weapon_glb(&valid_glb, WeaponClass::OneHandedBlade, bad_length),
            Err(RigError::InvalidWeapon {
                cause: WeaponCause::InvalidTargetLength,
            })
        );
    }
    assert_eq!(
        normalize_weapon_glb(b"not-a-glb", WeaponClass::OneHandedBlade, 1.0),
        Err(RigError::InvalidGlb {
            cause: GlbCause::NotGlb,
        })
    );
}
