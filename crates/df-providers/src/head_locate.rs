//! Provider-neutral head geometry retained for stored layouts.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadBox {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocatedHead {
    pub id: String,
    pub head: HeadBox,
}
