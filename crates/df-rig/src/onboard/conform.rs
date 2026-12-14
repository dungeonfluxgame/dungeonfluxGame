//! A fitted file rewritten to read as a convention of the table: [`conform_glb`] gives each
//! fitted node the name that convention has for its bone or tip and turns the figure upright
//! at its root nodes, so a loader that knows only the table reads a file fitted by structure or
//! by an advisor exactly as it reads the table's own rigs. Only node names and root transforms
//! change; the mesh, the skin and every index stay as they were.
use crate::convention::Conventions;
use crate::error::{FitCause, RigError};
use crate::glb::rewrite_glb_nodes;
use crate::rig::RiggedModel;
use crate::skeleton::StandardBone;

use super::RigFit;

/// `glb` (the file `fit` was made from) as a file of convention `name` of `conventions` (see
/// the module). A node that already has a name the convention uses, without playing that part,
/// is renamed `unfitted <index>`. A fit that matched `name` itself on an upright file gives the
/// bytes back unchanged.
///
/// Errors: [`RigError::InvalidFit`] with [`FitCause::Unmapped`] when the fit does not pass,
/// and with [`FitCause::ForeignFile`] when it names a node the file lacks;
/// [`RigError::UnknownConvention`]; what [`RiggedModel::from_glb`] gives for the file.
pub fn conform_glb(
    glb: &[u8],
    fit: &RigFit,
    conventions: &Conventions,
    name: &str,
) -> Result<Vec<u8>, RigError> {
    let convention = conventions.get(name)?;
    if !fit.passes() {
        return Err(RigError::InvalidFit {
            cause: FitCause::Unmapped,
        });
    }
    let rig = RiggedModel::from_glb(glb)?.rig;
    let mut wanted: Vec<(usize, String)> = Vec::new();
    for bone in StandardBone::ALL {
        if let (Some(fitted), Some(name)) =
            (fit.bones.get(&bone), convention.bone_names(bone).first())
        {
            wanted.push((fitted.node, name.clone()));
        }
        // The convention's tip names run knuckle to fingertip; a fit with fewer tips has the
        // outermost ones.
        let tips = fit.tips.get(&bone).map_or(&[][..], Vec::as_slice);
        let names = convention.tip_names(bone);
        for (fitted, name) in tips.iter().rev().zip(names.iter().rev()) {
            wanted.push((fitted.node, name.clone()));
        }
    }
    if wanted.iter().any(|(node, _)| *node >= rig.len()) {
        return Err(RigError::InvalidFit {
            cause: FitCause::ForeignFile,
        });
    }
    let mut names: Vec<(usize, String)> = (0..rig.len())
        .filter(|node| wanted.iter().all(|(taken, _)| taken != node))
        .filter(|node| wanted.iter().any(|(_, name)| name == rig.name(*node)))
        .map(|node| (node, format!("unfitted {node}")))
        .collect();
    names.extend(
        wanted
            .into_iter()
            .filter(|(node, name)| rig.name(*node) != name),
    );
    let turn = fit.upright_turn().filter(|_| !fit.is_upright());
    if names.is_empty() && turn.is_none() {
        return Ok(glb.to_vec());
    }
    rewrite_glb_nodes(glb, turn, &names)
}
