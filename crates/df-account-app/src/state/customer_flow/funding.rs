//! Campaign funding, pace presets, and session compute allocation (plan 9.9).

use super::super::{
    Effect, Field, FocusTarget, Form, Intent, Model, OperationSlot, Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, Reply},
    money::parse_dollars,
    wire::{AllocateRequest, ApiError, FundingView, PacePreset, Refusal, SetPaceRequest},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaceEdit {
    pub campaign_id: String,
    pub preset: PacePreset,
    pub custom: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateEdit {
    pub session_id: String,
    pub amount: String,
    pub consents_to_host_spending: bool,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundingScreen {
    pub funding: Remote<FundingView>,
    pub edit: Option<PaceEdit>,
    pub allocation: Option<AllocateEdit>,
    pub saved_campaign: Option<String>,
}

pub(in crate::state) fn preset_from_name(name: &str) -> Option<PacePreset> {
    [
        PacePreset::Story,
        PacePreset::Immersive,
        PacePreset::Cinematic,
        PacePreset::Custom,
    ]
    .into_iter()
    .find(|preset| crate::copy::preset_value(*preset) == name)
}

impl Model {
    pub(super) fn enter_funding(&mut self) -> Vec<Effect> {
        self.screen = Screen::Funding(FundingScreen {
            funding: Remote::Loading,
            edit: None,
            allocation: None,
            saved_campaign: None,
        });
        vec![self.api(ApiCall::Funding)]
    }

    pub(super) fn funding_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::EditPace { campaign_id }, Screen::Funding(screen)) => {
                let Some(campaign) = screen.funding.ready().and_then(|funding| {
                    funding
                        .campaigns
                        .iter()
                        .find(|campaign| campaign.campaign_id == campaign_id)
                }) else {
                    return Vec::new();
                };
                if !campaign.can_choose_pace {
                    return Vec::new();
                }
                screen.edit = Some(PaceEdit {
                    preset: campaign.preset,
                    custom: crate::money::cents(u64::from(campaign.ceiling_cents_per_hour))
                        .trim_start_matches('$')
                        .to_owned(),
                    campaign_id,
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                screen.saved_campaign = None;
                vec![self.issue_operation(OperationSlot::Primary)]
            }
            (Intent::EditAllocation { session_id }, Screen::Funding(screen)) => {
                let has_session = screen.funding.ready().is_some_and(|funding| {
                    funding.campaigns.iter().any(|campaign| {
                        campaign
                            .session
                            .as_ref()
                            .is_some_and(|session| session.session_id == session_id)
                    })
                });
                if !has_session {
                    return Vec::new();
                }
                screen.allocation = Some(AllocateEdit {
                    session_id,
                    amount: String::new(),
                    consents_to_host_spending: false,
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                screen.saved_campaign = None;
                vec![self.issue_operation(OperationSlot::Secondary)]
            }
            (Intent::CancelEdit, Screen::Funding(screen)) => {
                screen.edit = None;
                screen.allocation = None;
                Vec::new()
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_funding(&mut self, field: Field, value: &str) -> bool {
        match (&mut self.screen, field) {
            (Screen::Funding(screen), Field::PacePreset) => {
                if let (Some(edit), Some(preset)) = (screen.edit.as_mut(), preset_from_name(value))
                {
                    edit.preset = preset;
                }
                true
            }
            (Screen::Funding(screen), Field::CustomCeiling) => {
                if let Some(edit) = screen.edit.as_mut() {
                    value.clone_into(&mut edit.custom);
                }
                true
            }
            (Screen::Funding(screen), Field::AllocateAmount) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    value.clone_into(&mut edit.amount);
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn submit_funding(&mut self, form: Form) -> Vec<Effect> {
        let generation = self.generation;
        let call = match (&mut self.screen, form) {
            (Screen::Funding(screen), Form::Pace) => {
                let Some(funding) = screen.funding.ready() else {
                    return Vec::new();
                };
                let Some(edit) = screen.edit.as_mut() else {
                    return Vec::new();
                };
                let Some(operation) = edit.operation.ready().cloned() else {
                    return Vec::new();
                };
                if edit.submit.is_sending() {
                    return Vec::new();
                }
                let custom_ceiling_cents_per_hour = if edit.preset == PacePreset::Custom {
                    let range = funding.custom_minimum_cents_per_hour
                        ..=funding.custom_maximum_cents_per_hour;
                    match parse_dollars(&edit.custom) {
                        Ok(cents) if range.contains(&cents) => Some(cents),
                        _ => {
                            edit.submit =
                                Submit::Refused(ApiError::refused(Refusal::CeilingOutOfRange));
                            return Vec::new();
                        }
                    }
                } else {
                    None
                };
                edit.submit = Submit::Sending;
                ApiCall::SetPace(SetPaceRequest {
                    campaign_id: edit.campaign_id.clone(),
                    preset: edit.preset,
                    custom_ceiling_cents_per_hour,
                    operation,
                })
            }
            (Screen::Funding(screen), Form::Allocate) => {
                let Some(edit) = screen.allocation.as_mut() else {
                    return Vec::new();
                };
                let Some(operation) = edit.operation.ready().cloned() else {
                    return Vec::new();
                };
                if edit.submit.is_sending() {
                    return Vec::new();
                }
                let Some(amount_cents) =
                    parse_dollars(&edit.amount).ok().filter(|cents| *cents > 0)
                else {
                    edit.submit = Submit::Refused(ApiError::refused(Refusal::AmountOutOfRange));
                    return vec![Effect::Focus(FocusTarget::ErrorSummary)];
                };
                if !edit.consents_to_host_spending {
                    edit.submit = Submit::Refused(ApiError::refused(Refusal::ConsentRequired));
                    return vec![Effect::Focus(FocusTarget::ErrorSummary)];
                }
                edit.submit = Submit::Sending;
                ApiCall::Allocate(AllocateRequest {
                    session_id: edit.session_id.clone(),
                    amount_cents,
                    consents_to_host_spending: true,
                    operation,
                })
            }
            _ => return Vec::new(),
        };
        vec![Effect::Api { generation, call }]
    }

    pub(super) fn funding_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match (reply, &mut self.screen) {
            (Reply::Funding(result), Screen::Funding(screen)) => {
                screen.funding = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Allocated(result), Screen::Funding(screen)) => match result {
                Ok(funding) => {
                    screen.saved_campaign = screen.allocation.take().and_then(|edit| {
                        funding.campaigns.iter().find_map(|campaign| {
                            let session = campaign.session.as_ref()?;
                            (session.session_id == edit.session_id)
                                .then(|| campaign.campaign_id.clone())
                        })
                    });
                    screen.funding = Remote::Ready(funding);
                    Vec::new()
                }
                Err(error) => {
                    if let Some(edit) = screen.allocation.as_mut() {
                        edit.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PaceSaved(result), Screen::Funding(screen)) => match result {
                Ok(funding) => {
                    screen.saved_campaign = screen.edit.take().map(|edit| edit.campaign_id);
                    screen.funding = Remote::Ready(funding);
                    Vec::new()
                }
                Err(error) => {
                    if let Some(edit) = screen.edit.as_mut() {
                        edit.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (reply, _) => self.campaign_reply(reply),
        }
    }
}
