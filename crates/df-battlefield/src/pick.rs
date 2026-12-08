//! Which grid square lies under a point on the screen, for the page's inspect mode; kept free of
//! the page so it is tested natively. Each open square's outline at its floor height is projected
//! with the frame's camera; of the squares whose outline holds the point, the one nearest the eye
//! wins, so a ledge in front hides the floor behind it.
use crate::wire::GridView;

/// The open square of `grid` under screen point `at`, with `project` taking a world point to the
/// screen (`None` behind the camera) and `eye` the camera's position.
pub fn square_under(
    grid: &GridView,
    at: [f32; 2],
    eye: [f32; 3],
    project: impl Fn([f32; 3]) -> Option<[f32; 2]>,
) -> Option<[u16; 2]> {
    let mut nearest: Option<(f32, [u16; 2])> = None;
    for row in 0..grid.rows {
        for col in 0..grid.cols {
            let Some(floor) = grid.height_m(col, row) else {
                continue;
            };
            let corner = |dc: u16, dr: u16| {
                project([
                    grid.origin_m[0] + f32::from(col + dc) * grid.square_m,
                    floor,
                    grid.origin_m[2] + f32::from(row + dr) * grid.square_m,
                ])
            };
            let (Some(a), Some(b), Some(c), Some(d)) =
                (corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1))
            else {
                continue;
            };
            if !inside([a, b, c, d], at) {
                continue;
            }
            let centre = grid.square_centre_m(col, row);
            let distance: f32 = (0..3).map(|axis| (centre[axis] - eye[axis]).powi(2)).sum();
            if nearest.is_none_or(|(best, _)| distance < best) {
                nearest = Some((distance, [col, row]));
            }
        }
    }
    nearest.map(|(_, square)| square)
}

/// Whether `point` lies inside the convex `quad` (corners in order, either way round).
fn inside(quad: [[f32; 2]; 4], point: [f32; 2]) -> bool {
    let sides: Vec<f32> = (0..4)
        .map(|side| {
            let (from, to) = (quad[side], quad[(side + 1) % 4]);
            (to[0] - from[0]) * (point[1] - from[1]) - (to[1] - from[1]) * (point[0] - from[0])
        })
        .collect();
    sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
}
