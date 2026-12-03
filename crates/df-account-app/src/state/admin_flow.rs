//! The operator console (plan 9.13, 7.3): account lookup, the full ledger, refunds, goodwill
//! credits, disputes, reconciliation, provider health, the review queue and the audit log.
//!
//! Every mutation carries a reason and an operation id; the server checks the capability, records
//! the audit row and refuses what the account may not do. Hiding a control here is presentation.

use super::{
    Effect, Field, FocusTarget, Form, Intent, Model, OperationSlot, Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, ProviderSwitch, Reply},
    money::parse_dollars,
    route::AdminRoute,
    wire::{
        AdminAccountDetail, AdminAccountRow, AdminActionRequest, AdminActionView,
        AdminChildDeletionRequest, AdminHolderRequest, AdminProfileResetRequest,
        AdminRecordEraseRequest, AdminResendRequest, AdminRevokeSessionRequest, AdminSummary,
        AdminUnsuspendRequest, ApiError, AuditAction, AuditRow, DisputeRow, GoodwillCreditRequest,
        HolderCheck, MAXIMUM_REASON_CHARS, ProviderRow, ReasonRequest, ReconciliationView,
        RefundRequest, Refusal, ResendLink, ReviewDecision, ReviewDecisionRequest, ReviewItem,
        SuspensionRecordView, TableAction, TableActionRequest, TableDetailView, TableHealth,
        TableListView,
    },
};

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "the model holds one screen at a time, so boxing the account screen only adds an indirection"
)]
pub enum AdminScreen {
    Summary(Remote<AdminSummary>),
    Accounts(SearchScreen),
    Account(AccountScreen),
    Disputes(RowsScreen<DisputeRow>),
    Reconciliation(Remote<ReconciliationView>),
    Providers(RowsScreen<ProviderRow>),
    Review(RowsScreen<ReviewItem>),
    Audit(AuditScreen),
    /// The read-only staff list.
    Staff(Remote<crate::wire::StaffView>),
    /// Suspension records by address (`planning/admin-controls.md` section 7): dates only.
    Records(RecordsScreen),
    /// Live game tables list (`planning/live-tables.md` phase D).
    Tables(TablesScreen),
    /// One live game table's diagnostic detail and staff actions.
    Table(TableDetailScreen),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TablesScreen {
    pub list: Remote<TableListView>,
    pub health: Option<TableHealth>,
    pub query: String,
    pub refresh_failed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableActionForm {
    pub action: TableAction,
    pub reason: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableDetailScreen {
    pub session_id: String,
    pub detail: Remote<TableDetailView>,
    pub action: Option<TableActionForm>,
    pub last: Option<AdminActionView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchScreen {
    pub query: String,
    pub results: Option<Remote<Vec<AdminAccountRow>>>,
    pub submit: Submit,
    pub standing: String,
    pub verified: String,
    pub has_balance: String,
    pub sort: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundForm {
    pub lot_id: Option<String>,
    pub amount: String,
    pub reason: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreditGrantForm {
    pub amount: String,
    pub reason: String,
    pub support_case: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountScreen {
    pub account_id: String,
    pub detail: Remote<AdminAccountDetail>,
    pub refund: RefundForm,
    pub credit: CreditGrantForm,
    pub last: Option<AdminActionView>,
    pub tab: crate::wire::AdminTab,
    /// The open confirm step of a staff action, if any.
    pub staff_action: Option<StaffActionForm>,
}

/// A staff action on one account (`planning/admin-controls.md` sections 5 and 8).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StaffActionKind {
    Suspend,
    /// Ends the suspension the page showed (its operation id).
    Unsuspend {
        suspension: String,
    },
    SignOutEverywhere,
    RevokeSession {
        session_id: String,
    },
    ResendVerification,
    ResendReset,
    ResetProfile,
    DeleteAccount,
    RestoreAccount,
    DeleteChild,
    ClearSignupFlag,
}

impl StaffActionKind {
    /// Re-send links needs no code (`planning/admin-controls.md` section 3).
    pub const fn needs_code(&self) -> bool {
        !matches!(self, Self::ResendVerification | Self::ResendReset)
    }
}

/// The confirm step: what will happen, the reason and a fresh code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaffActionForm {
    pub kind: StaffActionKind,
    pub reason: String,
    pub code: String,
    /// Sign out everywhere only: also send a reset link.
    pub send_reset: bool,
    /// Reset profile only: the parts to reset (all on when the step opens).
    pub clear_display_name: bool,
    pub reset_email_preferences: bool,
    pub hold_portraits: bool,
    /// Delete and restore only: the date the holder asked (`YYYY-MM-DD`).
    pub requested_on: String,
    /// Delete child only: the second confirmation (off when the step opens).
    pub confirm_child: bool,
    pub operation: Remote<String>,
    pub submit: Submit,
}

impl StaffActionForm {
    /// The client's checks before a send; the server checks everything again.
    fn refusal(&self) -> Option<Refusal> {
        match self.kind {
            StaffActionKind::ResetProfile => {
                (!(self.clear_display_name || self.reset_email_preferences || self.hold_portraits))
                    .then_some(Refusal::ProfileResetNothingChosen)
            }
            StaffActionKind::DeleteAccount | StaffActionKind::RestoreAccount => self
                .requested_on
                .trim()
                .is_empty()
                .then_some(Refusal::RequestDateInvalid),
            StaffActionKind::DeleteChild => {
                (!self.confirm_child).then_some(Refusal::ChildDeletionNotConfirmed)
            }
            _ => None,
        }
    }
}

/// The suspension records page: one lookup by address, and the erasure of the record it found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordsScreen {
    pub email: String,
    /// The address the last lookup asked for; an erasure acts on this one.
    pub looked_up: String,
    /// The last lookup's answer, once one came back.
    pub answer: Option<SuspensionRecordView>,
    pub lookup_submit: Submit,
    pub erase_reason: String,
    pub operation: Remote<String>,
    pub erase_submit: Submit,
    pub last: Option<AdminActionView>,
}

/// The audit log: its rows, the one open reverse step and the last result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditScreen {
    pub rows: Remote<Vec<AuditRow>>,
    pub reverse: Option<ReverseForm>,
    pub last: Option<AdminActionView>,
}

/// The confirm step of a reverse on one audit row (`planning/admin-controls.md` section 13).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReverseForm {
    pub audit_id: String,
    /// The row's action, which decides what the step says.
    pub action: AuditAction,
    pub reason: String,
    pub code: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

/// A list with at most one open reason form for one of its rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowsScreen<T> {
    pub rows: Remote<Vec<T>>,
    pub action: Option<ReasonAction>,
    pub last: Option<AdminActionView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActionTarget {
    DisputeEvidence {
        dispute_id: String,
    },
    Provider {
        provider_id: String,
        switch: ProviderSwitch,
    },
    Review {
        item_id: String,
        decision: ReviewDecision,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReasonAction {
    pub target: ActionTarget,
    pub reason: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

fn rows<T>() -> RowsScreen<T> {
    RowsScreen {
        rows: Remote::Loading,
        action: None,
        last: None,
    }
}

/// Refuses an empty or overlong reason (B plan 10.1: 1..=500 characters).
fn reason_refusal(reason: &str) -> Option<Refusal> {
    let length = reason.trim().chars().count();
    if length == 0 {
        Some(Refusal::ReasonRequired)
    } else if length > MAXIMUM_REASON_CHARS {
        Some(Refusal::ReasonTooLong)
    } else {
        None
    }
}

impl AdminScreen {
    pub(super) fn operation_issued(&mut self, slot: OperationSlot, operation: Remote<String>) {
        match (self, slot) {
            (Self::Account(screen), OperationSlot::StaffAction) => {
                if let Some(form) = screen.staff_action.as_mut() {
                    form.operation = operation;
                }
            }
            (Self::Account(screen), OperationSlot::Primary) => screen.refund.operation = operation,
            (Self::Account(screen), OperationSlot::Secondary) => {
                screen.credit.operation = operation;
            }
            (Self::Records(screen), OperationSlot::Records) => screen.operation = operation,
            (Self::Audit(screen), OperationSlot::Primary) => {
                if let Some(form) = screen.reverse.as_mut() {
                    form.operation = operation;
                }
            }
            (Self::Disputes(screen), _) => set_action_operation(&mut screen.action, operation),
            (Self::Providers(screen), _) => set_action_operation(&mut screen.action, operation),
            (Self::Review(screen), _) => set_action_operation(&mut screen.action, operation),
            (Self::Table(screen), OperationSlot::Primary) => {
                if let Some(form) = screen.action.as_mut() {
                    form.operation = operation;
                }
            }
            _ => {}
        }
    }

    pub(super) fn toggle_staff_field(&mut self, field: Field, is_on: bool) {
        if let Self::Account(screen) = self
            && let Some(form) = screen.staff_action.as_mut()
            && !form.submit.is_sending()
        {
            match field {
                Field::StaffActionSendReset => form.send_reset = is_on,
                Field::StaffActionClearDisplayName => form.clear_display_name = is_on,
                Field::StaffActionResetEmailPreferences => form.reset_email_preferences = is_on,
                Field::StaffActionHoldPortraits => form.hold_portraits = is_on,
                Field::StaffActionConfirmChild => form.confirm_child = is_on,
                _ => {}
            }
        }
    }

    fn action_mut(&mut self) -> Option<&mut ReasonAction> {
        match self {
            Self::Disputes(screen) => screen.action.as_mut(),
            Self::Providers(screen) => screen.action.as_mut(),
            Self::Review(screen) => screen.action.as_mut(),
            _ => None,
        }
    }
}

fn set_action_operation(action: &mut Option<ReasonAction>, operation: Remote<String>) {
    if let Some(action) = action.as_mut() {
        action.operation = operation;
    }
}

impl Model {
    pub(super) fn enter_admin(&mut self, route: AdminRoute) -> Vec<Effect> {
        let (screen, call) = match route {
            AdminRoute::Summary => (
                AdminScreen::Summary(Remote::Loading),
                Some(ApiCall::AdminSummary),
            ),
            AdminRoute::Accounts => (
                AdminScreen::Accounts(SearchScreen {
                    query: String::new(),
                    results: None,
                    submit: Submit::Idle,
                    standing: String::new(),
                    verified: String::new(),
                    has_balance: String::new(),
                    sort: "last_activity".to_owned(),
                }),
                None,
            ),
            AdminRoute::Account { account_id } => (
                AdminScreen::Account(AccountScreen {
                    account_id: account_id.clone(),
                    detail: Remote::Loading,
                    refund: RefundForm {
                        lot_id: None,
                        amount: String::new(),
                        reason: String::new(),
                        operation: Remote::Loading,
                        submit: Submit::Idle,
                    },
                    credit: CreditGrantForm {
                        amount: String::new(),
                        reason: String::new(),
                        support_case: String::new(),
                        operation: Remote::Loading,
                        submit: Submit::Idle,
                    },
                    last: None,
                    tab: crate::wire::AdminTab::Details,
                    staff_action: None,
                }),
                Some(ApiCall::AdminAccount { account_id }),
            ),
            AdminRoute::Disputes => (AdminScreen::Disputes(rows()), Some(ApiCall::Disputes)),
            AdminRoute::Reconciliation => (
                AdminScreen::Reconciliation(Remote::Loading),
                Some(ApiCall::Reconciliation),
            ),
            AdminRoute::Providers => (AdminScreen::Providers(rows()), Some(ApiCall::Providers)),
            AdminRoute::Review => (AdminScreen::Review(rows()), Some(ApiCall::ReviewQueue)),
            AdminRoute::Audit => (
                AdminScreen::Audit(AuditScreen {
                    rows: Remote::Loading,
                    reverse: None,
                    last: None,
                }),
                Some(ApiCall::Audit),
            ),
            AdminRoute::Staff => (
                AdminScreen::Staff(Remote::Loading),
                Some(ApiCall::StaffList),
            ),
            AdminRoute::SuspensionRecords => (
                AdminScreen::Records(RecordsScreen {
                    email: String::new(),
                    looked_up: String::new(),
                    answer: None,
                    lookup_submit: Submit::Idle,
                    erase_reason: String::new(),
                    operation: Remote::Loading,
                    erase_submit: Submit::Idle,
                    last: None,
                }),
                None,
            ),
            AdminRoute::Tables => (
                AdminScreen::Tables(TablesScreen {
                    list: Remote::Loading,
                    health: None,
                    query: String::new(),
                    refresh_failed: false,
                }),
                Some(ApiCall::AdminTables {
                    health: None,
                    query: None,
                }),
            ),
            AdminRoute::Table { session_id } => (
                AdminScreen::Table(TableDetailScreen {
                    session_id: session_id.clone(),
                    detail: Remote::Loading,
                    action: None,
                    last: None,
                }),
                Some(ApiCall::AdminTable { session_id }),
            ),
        };
        let is_account = matches!(screen, AdminScreen::Account(_));
        let is_records = matches!(screen, AdminScreen::Records(_));
        self.screen = Screen::Admin(screen);
        let mut effects: Vec<Effect> = call.into_iter().map(|call| self.api(call)).collect();
        if is_account {
            effects.push(self.issue_operation(OperationSlot::Primary));
            effects.push(self.issue_operation(OperationSlot::Secondary));
        }
        if is_records {
            effects.push(self.issue_operation(OperationSlot::Records));
        }
        effects
    }

    pub(super) fn admin_intent(&mut self, intent: Intent) -> Vec<Effect> {
        let Screen::Admin(screen) = &mut self.screen else {
            return Vec::new();
        };
        match (intent, screen) {
            (Intent::SelectAdminTab(tab), AdminScreen::Account(screen)) => {
                screen.tab = tab;
                Vec::new()
            }
            (Intent::SetAdminStanding(value), AdminScreen::Accounts(screen)) => {
                screen.standing = value;
                Vec::new()
            }
            (Intent::SetAdminVerified(value), AdminScreen::Accounts(screen)) => {
                screen.verified = value;
                Vec::new()
            }
            (Intent::SetAdminHasBalance(value), AdminScreen::Accounts(screen)) => {
                screen.has_balance = value;
                Vec::new()
            }
            (Intent::SetAdminSort(value), AdminScreen::Accounts(screen)) => {
                screen.sort = value;
                Vec::new()
            }
            (Intent::ChooseLot { lot_id }, AdminScreen::Account(screen)) => {
                screen.refund.lot_id = Some(lot_id);
                screen.refund.submit = Submit::Idle;
                Vec::new()
            }
            (Intent::OpenStaffAction(kind), AdminScreen::Account(screen)) => {
                let resets_profile = kind == StaffActionKind::ResetProfile;
                screen.staff_action = Some(StaffActionForm {
                    send_reset: kind == StaffActionKind::SignOutEverywhere,
                    clear_display_name: resets_profile,
                    reset_email_preferences: resets_profile,
                    hold_portraits: resets_profile,
                    requested_on: String::new(),
                    confirm_child: false,
                    kind,
                    reason: String::new(),
                    code: String::new(),
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                vec![
                    self.issue_operation(OperationSlot::StaffAction),
                    Effect::Focus(FocusTarget::Dialog),
                ]
            }
            (Intent::CancelEdit, AdminScreen::Account(screen)) => {
                screen.staff_action = None;
                Vec::new()
            }
            (Intent::ChooseTableHealth(health), AdminScreen::Tables(screen)) => {
                screen.health = health;
                screen.refresh_failed = false;
                let query = screen.query.trim().to_owned();
                vec![self.api(ApiCall::AdminTables {
                    health,
                    query: (!query.is_empty()).then_some(query),
                })]
            }
            (Intent::RefreshTables, AdminScreen::Tables(screen)) => {
                let health = screen.health;
                let query = screen.query.trim().to_owned();
                vec![self.api(ApiCall::AdminTables {
                    health,
                    query: (!query.is_empty()).then_some(query),
                })]
            }
            (Intent::RefreshTables, AdminScreen::Table(screen)) => {
                let session_id = screen.session_id.clone();
                vec![self.api(ApiCall::AdminTable { session_id })]
            }
            (Intent::OpenTableAction(action), AdminScreen::Table(screen)) => {
                screen.action = Some(TableActionForm {
                    action,
                    reason: String::new(),
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                vec![
                    self.issue_operation(OperationSlot::Primary),
                    Effect::Focus(FocusTarget::Dialog),
                ]
            }
            (Intent::CancelEdit, AdminScreen::Table(screen)) => {
                screen.action = None;
                Vec::new()
            }
            (Intent::OpenReverse(audit_id), AdminScreen::Audit(screen)) => {
                let Some(row) = screen
                    .rows
                    .ready()
                    .and_then(|rows| rows.iter().find(|row| row.audit_id == audit_id))
                    .filter(|row| row.reversible)
                else {
                    return Vec::new();
                };
                let action = row.action;
                screen.reverse = Some(ReverseForm {
                    audit_id,
                    action,
                    reason: String::new(),
                    code: String::new(),
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                vec![
                    self.issue_operation(OperationSlot::Primary),
                    Effect::Focus(FocusTarget::Dialog),
                ]
            }
            (Intent::OpenAction(target), screen) => {
                let action = Some(ReasonAction {
                    target,
                    reason: String::new(),
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                match screen {
                    AdminScreen::Disputes(screen) => screen.action = action,
                    AdminScreen::Providers(screen) => screen.action = action,
                    AdminScreen::Review(screen) => screen.action = action,
                    _ => return Vec::new(),
                }
                vec![self.issue_operation(OperationSlot::Primary)]
            }
            (Intent::CancelEdit, screen) => {
                match screen {
                    AdminScreen::Disputes(screen) => screen.action = None,
                    AdminScreen::Providers(screen) => screen.action = None,
                    AdminScreen::Review(screen) => screen.action = None,
                    AdminScreen::Audit(screen) => screen.reverse = None,
                    _ => {}
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn edit_admin(&mut self, field: Field, value: String) {
        let Screen::Admin(screen) = &mut self.screen else {
            return;
        };
        let slot = match (screen, field) {
            (AdminScreen::Accounts(screen), Field::SearchQuery) => &mut screen.query,
            (AdminScreen::Account(screen), Field::RefundAmount) => &mut screen.refund.amount,
            (AdminScreen::Account(screen), Field::RefundReason) => &mut screen.refund.reason,
            (AdminScreen::Account(screen), Field::CreditAmount) => &mut screen.credit.amount,
            (AdminScreen::Account(screen), Field::CreditReason) => &mut screen.credit.reason,
            (AdminScreen::Account(screen), Field::SupportCase) => &mut screen.credit.support_case,
            (AdminScreen::Account(screen), Field::StaffActionReason) => {
                match screen.staff_action.as_mut() {
                    Some(form) => &mut form.reason,
                    None => return,
                }
            }
            (AdminScreen::Account(screen), Field::StaffCode) => {
                match screen.staff_action.as_mut() {
                    Some(form) => &mut form.code,
                    None => return,
                }
            }
            (AdminScreen::Account(screen), Field::StaffActionRequestedOn) => {
                match screen.staff_action.as_mut() {
                    Some(form) => &mut form.requested_on,
                    None => return,
                }
            }
            (AdminScreen::Records(screen), Field::SuspensionEmail) => &mut screen.email,
            (AdminScreen::Records(screen), Field::SuspensionEraseReason) => {
                &mut screen.erase_reason
            }
            (AdminScreen::Audit(screen), Field::ReverseReason) => match screen.reverse.as_mut() {
                Some(form) => &mut form.reason,
                None => return,
            },
            (AdminScreen::Audit(screen), Field::StaffCode) => match screen.reverse.as_mut() {
                Some(form) => &mut form.code,
                None => return,
            },
            (AdminScreen::Tables(screen), Field::TableSearch) => &mut screen.query,
            (AdminScreen::Table(screen), Field::TableActionReason) => {
                match screen.action.as_mut() {
                    Some(form) => &mut form.reason,
                    None => return,
                }
            }
            (screen, Field::ActionReason) => match screen.action_mut() {
                Some(action) => &mut action.reason,
                None => return,
            },
            _ => return,
        };
        *slot = value;
    }

    pub(super) fn submit_admin(&mut self, form: Form) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Admin(screen) = &mut self.screen else {
            return Vec::new();
        };
        let call = match (screen, form) {
            (AdminScreen::Accounts(screen), Form::Search) => {
                if screen.query.trim().is_empty() || screen.submit.is_sending() {
                    return Vec::new();
                }
                screen.submit = Submit::Sending;
                screen.results = Some(Remote::Loading);
                ApiCall::AdminAccounts {
                    query: screen.query.trim().to_owned(),
                    standing: (!screen.standing.is_empty()).then(|| screen.standing.clone()),
                    verified: (!screen.verified.is_empty()).then(|| screen.verified.clone()),
                    has_balance: (!screen.has_balance.is_empty())
                        .then(|| screen.has_balance.clone()),
                    sort: Some(screen.sort.clone()),
                }
            }
            (AdminScreen::Account(screen), Form::Refund) => {
                let form = &mut screen.refund;
                let Some(lot) = screen.detail.ready().and_then(|detail| {
                    let lot_id = form.lot_id.as_ref()?;
                    detail
                        .refundable_lots
                        .iter()
                        .find(|lot| &lot.lot_id == lot_id)
                }) else {
                    form.submit = Submit::Refused(ApiError::refused(Refusal::AmountOutOfRange));
                    return Vec::new();
                };
                let amount = parse_dollars(&form.amount)
                    .ok()
                    .filter(|cents| (1..=lot.refundable_cents).contains(cents));
                let refusal = match (amount, reason_refusal(&form.reason)) {
                    (None, _) => Some(Refusal::AmountOutOfRange),
                    (Some(_), refusal) => refusal,
                };
                if let Some(refusal) = refusal {
                    form.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let (Some(amount_cents), Some(operation)) =
                    (amount, form.operation.ready().cloned())
                else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                ApiCall::Refund(RefundRequest {
                    account_id: screen.account_id.clone(),
                    lot_id: lot.lot_id.clone(),
                    amount_cents,
                    reason: form.reason.trim().to_owned(),
                    operation,
                })
            }
            (AdminScreen::Account(screen), Form::Goodwill) => {
                let form = &mut screen.credit;
                let amount = parse_dollars(&form.amount).ok().filter(|cents| *cents > 0);
                let refusal = if amount.is_none() {
                    Some(Refusal::AmountOutOfRange)
                } else if form.support_case.trim().is_empty() {
                    Some(Refusal::SupportCaseRequired)
                } else {
                    reason_refusal(&form.reason)
                };
                if let Some(refusal) = refusal {
                    form.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let (Some(amount_cents), Some(operation)) =
                    (amount, form.operation.ready().cloned())
                else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                ApiCall::GoodwillCredit(GoodwillCreditRequest {
                    account_id: screen.account_id.clone(),
                    amount_cents,
                    reason: form.reason.trim().to_owned(),
                    support_case: form.support_case.trim().to_owned(),
                    operation,
                })
            }
            (AdminScreen::Account(screen), Form::StaffAction) => {
                let Some(form) = screen.staff_action.as_mut() else {
                    return Vec::new();
                };
                let code = form.code.trim().to_owned();
                let refusal = reason_refusal(&form.reason)
                    .or_else(|| {
                        (form.kind.needs_code()
                            && !(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())))
                        .then_some(Refusal::StaffCodeRefused)
                    })
                    .or_else(|| form.refusal());
                if let Some(refusal) = refusal {
                    form.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let Some(operation) = form.operation.ready().cloned() else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                let account_id = screen.account_id.clone();
                let reason = form.reason.trim().to_owned();
                let action = AdminActionRequest {
                    operation: operation.clone(),
                    reason: reason.clone(),
                    code: code.clone(),
                    send_reset: false,
                };
                match form.kind.clone() {
                    StaffActionKind::Suspend => ApiCall::AdminSuspend {
                        account_id,
                        request: action,
                    },
                    StaffActionKind::SignOutEverywhere => ApiCall::AdminSignOutEverywhere {
                        account_id,
                        request: AdminActionRequest {
                            send_reset: form.send_reset,
                            ..action
                        },
                    },
                    StaffActionKind::Unsuspend { suspension } => ApiCall::AdminUnsuspend {
                        account_id,
                        request: AdminUnsuspendRequest {
                            operation,
                            reason,
                            code,
                            suspension,
                        },
                    },
                    StaffActionKind::RevokeSession { session_id } => ApiCall::AdminRevokeSession {
                        account_id,
                        request: AdminRevokeSessionRequest {
                            session_id,
                            reason,
                            operation,
                            code,
                        },
                    },
                    StaffActionKind::ResendVerification | StaffActionKind::ResendReset => {
                        ApiCall::AdminResendLink {
                            account_id,
                            request: AdminResendRequest {
                                operation,
                                reason,
                                link: if form.kind == StaffActionKind::ResendReset {
                                    ResendLink::PasswordReset
                                } else {
                                    ResendLink::Verification
                                },
                            },
                        }
                    }
                    StaffActionKind::ResetProfile => ApiCall::AdminResetProfile {
                        account_id,
                        request: AdminProfileResetRequest {
                            operation,
                            reason,
                            code,
                            clear_display_name: form.clear_display_name,
                            reset_email_preferences: form.reset_email_preferences,
                            hold_portraits: form.hold_portraits,
                        },
                    },
                    StaffActionKind::DeleteAccount => ApiCall::AdminDelete {
                        account_id,
                        request: holder_request(form, operation, reason, code),
                    },
                    StaffActionKind::RestoreAccount => ApiCall::AdminRestore {
                        account_id,
                        request: holder_request(form, operation, reason, code),
                    },
                    StaffActionKind::DeleteChild => ApiCall::AdminDeleteChild {
                        account_id,
                        request: AdminChildDeletionRequest {
                            operation,
                            reason,
                            code,
                            confirm_child: form.confirm_child,
                        },
                    },
                    StaffActionKind::ClearSignupFlag => ApiCall::AdminClearSignupFlag {
                        account_id,
                        request: action,
                    },
                }
            }
            (AdminScreen::Audit(screen), Form::Reverse) => {
                let Some(form) = screen.reverse.as_mut() else {
                    return Vec::new();
                };
                let code = form.code.trim().to_owned();
                let refusal = reason_refusal(&form.reason).or_else(|| {
                    (!(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())))
                        .then_some(Refusal::StaffCodeRefused)
                });
                if let Some(refusal) = refusal {
                    form.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let Some(operation) = form.operation.ready().cloned() else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                ApiCall::ReverseAction {
                    audit_id: form.audit_id.clone(),
                    request: AdminActionRequest {
                        operation,
                        reason: form.reason.trim().to_owned(),
                        code,
                        send_reset: false,
                    },
                }
            }
            (AdminScreen::Records(screen), Form::SuspensionLookup) => {
                let email = screen.email.trim().to_owned();
                if email.is_empty() || screen.lookup_submit.is_sending() {
                    return Vec::new();
                }
                screen.lookup_submit = Submit::Sending;
                screen.looked_up = email.clone();
                screen.answer = None;
                ApiCall::SuspensionRecord { email }
            }
            (AdminScreen::Records(screen), Form::SuspensionErase) => {
                let found = screen.answer.as_ref().is_some_and(|answer| answer.found);
                if !found || screen.erase_submit.is_sending() {
                    return Vec::new();
                }
                if let Some(refusal) = reason_refusal(&screen.erase_reason) {
                    screen.erase_submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let Some(operation) = screen.operation.ready().cloned() else {
                    return Vec::new();
                };
                screen.erase_submit = Submit::Sending;
                ApiCall::EraseSuspensionRecord(AdminRecordEraseRequest {
                    email: screen.looked_up.clone(),
                    reason: screen.erase_reason.trim().to_owned(),
                    operation,
                })
            }
            (AdminScreen::Tables(screen), Form::TableSearch) => {
                screen.refresh_failed = false;
                let query = screen.query.trim().to_owned();
                ApiCall::AdminTables {
                    health: screen.health,
                    query: (!query.is_empty()).then_some(query),
                }
            }
            (AdminScreen::Table(screen), Form::TableAction) => {
                let Some(form) = screen.action.as_mut() else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                if let Some(refusal) = reason_refusal(&form.reason) {
                    form.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let Some(operation) = form.operation.ready().cloned() else {
                    return Vec::new();
                };
                form.submit = Submit::Sending;
                ApiCall::AdminTableAction {
                    session_id: screen.session_id.clone(),
                    action: form.action,
                    request: TableActionRequest {
                        reason: form.reason.trim().to_owned(),
                        operation,
                        code: None,
                    },
                }
            }
            (screen, Form::Action) => {
                let Some(action) = screen.action_mut() else {
                    return Vec::new();
                };
                if let Some(refusal) = reason_refusal(&action.reason) {
                    action.submit = Submit::Refused(ApiError::refused(refusal));
                    return Vec::new();
                }
                let Some(operation) = action.operation.ready().cloned() else {
                    return Vec::new();
                };
                if action.submit.is_sending() {
                    return Vec::new();
                }
                action.submit = Submit::Sending;
                let request = ReasonRequest {
                    reason: action.reason.trim().to_owned(),
                    operation,
                };
                match action.target.clone() {
                    ActionTarget::DisputeEvidence { dispute_id } => ApiCall::DisputeEvidence {
                        dispute_id,
                        request,
                    },
                    ActionTarget::Provider {
                        provider_id,
                        switch,
                    } => ApiCall::SwitchProvider {
                        provider_id,
                        switch,
                        request,
                    },
                    ActionTarget::Review { item_id, decision } => ApiCall::DecideReview {
                        item_id,
                        request: ReviewDecisionRequest {
                            decision,
                            reason: request.reason,
                            operation: request.operation,
                        },
                    },
                }
            }
            _ => return Vec::new(),
        };
        vec![Effect::Api { generation, call }]
    }

    pub(super) fn admin_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Admin(screen) = &mut self.screen else {
            return Vec::new();
        };
        match (reply, screen) {
            (Reply::AdminSummary(result), AdminScreen::Summary(summary)) => {
                *summary = Remote::from_result(result);
                Vec::new()
            }
            (Reply::AdminAccounts(result), AdminScreen::Accounts(screen)) => {
                screen.submit = Submit::Idle;
                screen.results = Some(Remote::from_result(result));
                Vec::new()
            }
            (Reply::AdminAccount(result), AdminScreen::Account(screen)) => {
                screen.detail = Remote::from_result(result);
                Vec::new()
            }
            (Reply::AdminAction(result), AdminScreen::Account(screen))
                if screen
                    .staff_action
                    .as_ref()
                    .is_some_and(|form| form.submit.is_sending()) =>
            {
                match result {
                    Ok(view) => {
                        screen.staff_action = None;
                        screen.last = Some(view);
                        let account_id = screen.account_id.clone();
                        vec![
                            Effect::Api {
                                generation,
                                call: ApiCall::AdminAccount { account_id },
                            },
                            Effect::Focus(FocusTarget::Heading),
                        ]
                    }
                    Err(error) => {
                        if let Some(form) = screen.staff_action.as_mut() {
                            // A used or wrong code: the next attempt needs the next one.
                            form.code.clear();
                            form.submit = Submit::Refused(error);
                        }
                        vec![Effect::Focus(FocusTarget::ErrorSummary)]
                    }
                }
            }
            (Reply::AdminAction(result), AdminScreen::Account(screen)) => {
                let slot = if screen.refund.submit.is_sending() {
                    OperationSlot::Primary
                } else {
                    OperationSlot::Secondary
                };
                let submit = match slot {
                    OperationSlot::Primary => &mut screen.refund.submit,
                    OperationSlot::Secondary
                    | OperationSlot::Export
                    | OperationSlot::StaffAction
                    | OperationSlot::Records => &mut screen.credit.submit,
                };
                match result {
                    Ok(view) => {
                        *submit = Submit::Idle;
                        screen.last = Some(view);
                        match slot {
                            OperationSlot::Primary => {
                                screen.refund.amount.clear();
                                screen.refund.reason.clear();
                                screen.refund.lot_id = None;
                                screen.refund.operation = Remote::Loading;
                            }
                            OperationSlot::Secondary
                            | OperationSlot::Export
                            | OperationSlot::StaffAction
                            | OperationSlot::Records => {
                                screen.credit.amount.clear();
                                screen.credit.reason.clear();
                                screen.credit.support_case.clear();
                                screen.credit.operation = Remote::Loading;
                            }
                        }
                        let account_id = screen.account_id.clone();
                        vec![
                            Effect::IssueOperation { generation, slot },
                            Effect::Api {
                                generation,
                                call: ApiCall::AdminAccount { account_id },
                            },
                            Effect::Focus(FocusTarget::Heading),
                        ]
                    }
                    Err(error) => {
                        *submit = Submit::Refused(error);
                        vec![Effect::Focus(FocusTarget::ErrorSummary)]
                    }
                }
            }
            (Reply::SuspensionRecord(result), AdminScreen::Records(screen)) => match result {
                Ok(view) => {
                    screen.lookup_submit = Submit::Idle;
                    screen.answer = Some(view);
                    Vec::new()
                }
                Err(error) => {
                    screen.lookup_submit = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::AdminAction(result), AdminScreen::Records(screen)) => match result {
                Ok(view) => {
                    screen.erase_submit = Submit::Idle;
                    screen.answer = None;
                    screen.erase_reason.clear();
                    screen.operation = Remote::Loading;
                    screen.last = Some(view);
                    vec![
                        Effect::IssueOperation {
                            generation,
                            slot: OperationSlot::Records,
                        },
                        Effect::Focus(FocusTarget::Heading),
                    ]
                }
                Err(error) => {
                    screen.erase_submit = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::AdminAction(result), AdminScreen::Audit(screen)) => match result {
                Ok(view) => {
                    screen.reverse = None;
                    screen.last = Some(view);
                    vec![
                        Effect::Api {
                            generation,
                            call: ApiCall::Audit,
                        },
                        Effect::Focus(FocusTarget::Heading),
                    ]
                }
                Err(error) => {
                    if let Some(form) = screen.reverse.as_mut() {
                        // A used or wrong code: the next attempt needs the next one.
                        form.code.clear();
                        form.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::AdminAction(result), AdminScreen::Table(screen)) => match result {
                Ok(view) => {
                    screen.action = None;
                    screen.last = Some(view);
                    let session_id = screen.session_id.clone();
                    vec![
                        Effect::Api {
                            generation,
                            call: ApiCall::AdminTable { session_id },
                        },
                        Effect::Focus(FocusTarget::Heading),
                    ]
                }
                Err(error) => {
                    if let Some(form) = screen.action.as_mut() {
                        form.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::AdminAction(result), screen) => {
                let reload = match screen {
                    AdminScreen::Disputes(_) => ApiCall::Disputes,
                    AdminScreen::Providers(_) => ApiCall::Providers,
                    AdminScreen::Review(_) => ApiCall::ReviewQueue,
                    _ => return Vec::new(),
                };
                match result {
                    Ok(view) => {
                        match screen {
                            AdminScreen::Disputes(rows) => finish_action(rows, view),
                            AdminScreen::Providers(rows) => finish_action(rows, view),
                            AdminScreen::Review(rows) => finish_action(rows, view),
                            _ => {}
                        }
                        vec![
                            Effect::Api {
                                generation,
                                call: reload,
                            },
                            Effect::Focus(FocusTarget::Heading),
                        ]
                    }
                    Err(error) => {
                        if let Some(action) = screen.action_mut() {
                            action.submit = Submit::Refused(error);
                        }
                        vec![Effect::Focus(FocusTarget::ErrorSummary)]
                    }
                }
            }
            (Reply::Disputes(result), AdminScreen::Disputes(screen)) => {
                screen.rows = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Reconciliation(result), AdminScreen::Reconciliation(view)) => {
                *view = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Providers(result), AdminScreen::Providers(screen)) => {
                screen.rows = Remote::from_result(result);
                Vec::new()
            }
            (Reply::ReviewQueue(result), AdminScreen::Review(screen)) => {
                screen.rows = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Audit(result), AdminScreen::Audit(screen)) => {
                screen.rows = Remote::from_result(result);
                Vec::new()
            }
            (Reply::AdminTables(result), AdminScreen::Tables(screen)) => match result {
                Ok(view) => {
                    screen.list = Remote::Ready(view);
                    screen.refresh_failed = false;
                    Vec::new()
                }
                Err(error) => {
                    if screen.list.ready().is_some() {
                        screen.refresh_failed = true;
                    } else {
                        screen.list = Remote::Failed(error);
                    }
                    Vec::new()
                }
            },
            (Reply::AdminTable(result), AdminScreen::Table(screen)) => {
                screen.detail = Remote::from_result(result);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// The holder request of a delete or restore: the date the holder asked and the check made.
fn holder_request(
    form: &StaffActionForm,
    operation: String,
    reason: String,
    code: String,
) -> AdminHolderRequest {
    AdminHolderRequest {
        operation,
        reason,
        code,
        requested_on: form.requested_on.trim().to_owned(),
        checked_by: HolderCheck::ReplyFromEmailOfRecord,
    }
}

fn finish_action<T>(screen: &mut RowsScreen<T>, view: AdminActionView) {
    screen.action = None;
    screen.last = Some(view);
}
