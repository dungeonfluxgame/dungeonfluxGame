//! Procedural character cloth garments and fitted outerwear,
//! NeDO rest-geometry / topology / CSR builder, analytical Mixamo bone capsule colliders, and
//! packed WebGPU NeDO weight loader.
//!
//! Compiles on both native (for full unit tests) and `wasm32`.

mod assemble;
mod fabric;
mod nedo;
mod pattern;
pub mod props;
mod rig;
pub mod wardrobe;

pub use assemble::{
    CONTACT_WORDS, ClothBufferOffsets, ClothSimMesh, DEFAULT_CLEARANCE, DEFAULT_GAP, MAX_GARMENTS,
};
pub use fabric::{
    FabricPhysics, FabricPreset, FabricShading, GarmentKind, GarmentSpec, hex_to_linear,
    srgb_to_linear,
};
pub use nedo::{
    NEDO_BODY_U32_COUNT, NEDO_WEIGHT_MAGIC, NEDO_WEIGHT_VERSION, NEDO_WIDTH, NedoWeights,
};
pub use rig::{
    BodyCapsule, BodyRigFrame, MAX_BODY_CAPSULES, PinAnchor, PinBinding, build_body_colliders,
};

use assemble::MeshAssembler;
use rig::{add, body_offset, dot, hip_offset, length, lerp, lerp3, scale3, sub};
use wardrobe::Cut;
