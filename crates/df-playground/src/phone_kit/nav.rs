//! Where a phone is in its pages: the page open, the pages it came from and whether the "more"
//! sheet is up. It is presentation state only (the demo's, and the live phone's tab bar): a tap
//! carries an action string, `NavAction` reads it, and `PhoneNav` applies it. No host is asked.

/// The prefix of an action that opens a page: `page:bag`.
const PAGE_PREFIX: &str = "page:";
/// The page name that stands for the page before this one.
const BACK_PAGE: &str = "back";
/// The action of the bar's "more" slot.
pub const MORE_ACTION: &str = "more";
/// The action of a tap outside the open "more" sheet.
pub const CLOSE_MORE_ACTION: &str = "more-close";
/// The action that opens the confirmation sheet before leaving the table.
pub const CONFIRM_LEAVE_ACTION: &str = "more-confirm-leave";
/// The action that opens the confirmation sheet for Shared Session Compute Authorization.
pub const CONFIRM_COMPUTE_ACTION: &str = "more-confirm-compute";
/// The action that dismisses an open confirmation sheet without acting.
pub const CANCEL_CONFIRM_ACTION: &str = "more-confirm-cancel";
/// Prefix of an action that selects the Shared Session Compute Authorization amount (in cents).
const SELECT_COMPUTE_PREFIX: &str = "more-compute-cents:";
/// Selectable Shared Session Compute Authorization presets (in USD cents): $5, $10, $25, $50, $100.
pub const SESSION_COMPUTE_PRESET_CENTS: [u64; 5] = [500, 1_000, 2_500, 5_000, 10_000];

/// The action that selects `cents` inside the Shared Session Compute Authorization sheet.
pub fn select_compute_action(cents: u64) -> String {
    format!("{SELECT_COMPUTE_PREFIX}{cents}")
}

/// A high-stakes action from the More sheet currently awaiting explicit user confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoreConfirm {
    Leave,
    ComputeAuth,
}

/// The action that opens page `key`.
pub fn page_action(key: &str) -> String {
    format!("{PAGE_PREFIX}{key}")
}

/// What a tap on the bar or in a page asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavAction {
    Go(String),
    Back,
    ToggleMore,
    CloseMore,
    AskLeave,
    AskCompute,
    SelectComputeCents(u64),
    CancelConfirm,
}

impl NavAction {
    /// The navigation an action string asks for, or `None` when it is something else's.
    pub fn parse(action: &str) -> Option<Self> {
        if action == MORE_ACTION {
            return Some(Self::ToggleMore);
        }
        if action == CLOSE_MORE_ACTION {
            return Some(Self::CloseMore);
        }
        if action == CONFIRM_LEAVE_ACTION {
            return Some(Self::AskLeave);
        }
        if action == CONFIRM_COMPUTE_ACTION {
            return Some(Self::AskCompute);
        }
        if action == CANCEL_CONFIRM_ACTION {
            return Some(Self::CancelConfirm);
        }
        if let Some(raw) = action.strip_prefix(SELECT_COMPUTE_PREFIX)
            && let Ok(cents) = raw.parse::<u64>()
            && SESSION_COMPUTE_PRESET_CENTS.contains(&cents)
        {
            return Some(Self::SelectComputeCents(cents));
        }
        match action.strip_prefix(PAGE_PREFIX)? {
            BACK_PAGE => Some(Self::Back),
            page if !page.is_empty() => Some(Self::Go(page.to_owned())),
            _ => None,
        }
    }
}

/// The page open and the way back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneNav {
    pub page: String,
    history: Vec<String>,
    pub more_open: bool,
    pub confirm: Option<MoreConfirm>,
    pub compute_cents: u64,
}

impl PhoneNav {
    pub fn new(page: &str) -> Self {
        Self {
            page: page.to_owned(),
            history: Vec::new(),
            more_open: false,
            confirm: None,
            compute_cents: SESSION_COMPUTE_PRESET_CENTS[0],
        }
    }

    /// Applies one tap. Opening a page closes the "more" sheet; going back with nowhere to go
    /// back to stays where it is.
    pub fn apply(&mut self, action: NavAction) {
        match action {
            NavAction::Go(page) => {
                if page != self.page {
                    let before = std::mem::replace(&mut self.page, page);
                    self.history.push(before);
                }
                self.more_open = false;
                self.confirm = None;
            }
            NavAction::Back => {
                if let Some(before) = self.history.pop() {
                    self.page = before;
                }
                self.more_open = false;
                self.confirm = None;
            }
            NavAction::ToggleMore => {
                self.more_open = !self.more_open;
                self.confirm = None;
            }
            NavAction::CloseMore => {
                self.more_open = false;
                self.confirm = None;
            }
            NavAction::AskLeave => {
                self.more_open = false;
                self.confirm = Some(MoreConfirm::Leave);
            }
            NavAction::AskCompute => {
                self.more_open = false;
                self.confirm = Some(MoreConfirm::ComputeAuth);
            }
            NavAction::SelectComputeCents(cents) => {
                self.compute_cents = cents;
            }
            NavAction::CancelConfirm => {
                self.confirm = None;
            }
        }
    }
}
