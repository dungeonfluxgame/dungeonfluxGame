//! The store contract: scenarios every `AccountStore` must pass, driven through the real service
//! with the fake clock and the recording mail sender. `store_contract_tests!` turns them into
//! tests for one store; this crate runs them on the memory store, `df-persistence` on PostgreSQL.

mod closure;
mod credentials;
mod harness;
mod moderation;
mod provider;
mod security;

pub use closure::{
    a_completed_closure_leaves_campaigns_and_new_blockers_keep_the_account_closing,
    a_login_after_the_closing_window_does_not_reopen_the_account,
    a_login_that_read_the_clock_in_the_window_cannot_reopen_a_completing_account,
    a_pass_closes_out_a_bounded_batch_and_the_next_pass_continues,
    closing_an_account_signs_out_and_logging_in_within_the_window_reopens_it,
    closing_is_blocked_while_the_account_owns_or_hosts_an_active_campaign,
    closing_needs_a_fresh_proof_within_five_minutes,
    closing_schedules_archived_deletions_cancels_proposals_and_reopening_undoes_them,
    retention_deletes_a_closed_accounts_personal_data_after_the_window,
};
pub use credentials::{
    a_double_submitted_signup_creates_one_account_and_one_message,
    a_password_change_signs_out_other_devices_and_rotates_this_one,
    a_reset_for_an_unknown_address_sends_nothing,
    a_reset_link_works_once_within_fifteen_minutes_and_signs_out_everywhere,
    an_email_change_needs_both_addresses_to_confirm,
    one_account_cannot_revoke_or_see_another_accounts_sessions,
    signing_out_other_devices_keeps_this_one,
    signing_up_with_a_registered_address_looks_the_same_and_warns_its_owner,
    signup_verify_login_and_logout_work_end_to_end, the_old_address_can_cancel_an_email_change,
    verifying_replaces_the_sign_up_password_and_ends_earlier_sessions,
    verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions,
};
pub use harness::{Fixture, Harness, NEW_PASSWORD, PASSWORD, START_MS, client, provider_harness};
pub use moderation::{
    a_deleted_suspended_account_leaves_a_record_that_flags_a_new_sign_up,
    a_suspended_account_is_signed_out_and_cannot_sign_in_until_unsuspended,
    a_suspension_record_that_goes_takes_its_open_sign_up_flag,
    staff_reverse_pins_refuse_a_superseded_state,
};
pub use provider::{
    a_leftover_provider_user_is_replaced_and_a_verified_one_is_not,
    a_provider_failure_keeps_one_account_and_the_pass_goes_on,
    a_provider_identity_links_once_per_account_and_provider_even_when_linked_at_once,
    a_provider_outage_is_unavailable_and_a_lost_sign_up_answer_is_unknown,
    a_provider_reset_for_an_unknown_address_sends_nothing,
    a_provider_reset_works_once_and_signs_out_everywhere,
    a_provider_that_does_not_require_verification_signs_an_unverified_person_in,
    a_provider_that_requires_its_own_verification_is_a_refused_sign_in_like_any_other,
    a_registered_address_signs_up_like_a_new_one_and_warns_its_owner_at_the_provider,
    a_second_provider_user_with_the_same_address_cannot_take_over_a_linked_account,
    a_slow_provider_reset_does_not_hold_up_the_mail_behind_it,
    a_wrong_password_and_an_unknown_address_look_alike_at_the_provider,
    password_and_email_changes_are_not_offered_while_the_provider_holds_them,
    provider_sign_up_takes_the_same_time_for_a_new_and_a_registered_address,
    provider_signup_verify_login_and_logout_work_end_to_end,
    the_provider_checks_the_password_for_sensitive_actions_and_closing_deletes_its_user,
    verifying_at_the_provider_replaces_its_password_and_a_refused_password_leaves_the_link,
};
pub use security::{
    a_data_check_holding_the_last_password_attempt_keeps_it_until_it_ends,
    a_sign_in_holding_the_last_password_attempt_keeps_it_until_it_ends,
    an_export_holds_the_account_and_its_security_history_and_no_secrets,
    an_operator_lookup_finds_an_account_by_exact_address_or_id_only,
    local_passwords_are_refused_on_a_public_https_origin_unless_a_dev_flag_says_otherwise,
    two_sign_ins_for_an_address_run_at_once_and_a_third_waits,
};

/// The closure scenarios, for stores that also model the campaign owner's participant
/// (`fakes::CampaignSeeding`).
#[macro_export]
macro_rules! closure_contract_tests {
    ($make:path) => {
        $crate::store_contract_tests!(@each $make;
            closing_is_blocked_while_the_account_owns_or_hosts_an_active_campaign,
            closing_schedules_archived_deletions_cancels_proposals_and_reopening_undoes_them,
            a_completed_closure_leaves_campaigns_and_new_blockers_keep_the_account_closing
        );
    };
}

/// Generates one `#[test]` per contract scenario for the fixture `$make` (an async function
/// returning a `contract::Fixture`).
#[macro_export]
macro_rules! store_contract_tests {
    ($make:path) => {
        $crate::store_contract_tests!(@each $make;
            signup_verify_login_and_logout_work_end_to_end,
            a_double_submitted_signup_creates_one_account_and_one_message,
            signing_up_with_a_registered_address_looks_the_same_and_warns_its_owner,
            a_password_change_signs_out_other_devices_and_rotates_this_one,
            a_reset_link_works_once_within_fifteen_minutes_and_signs_out_everywhere,
            a_reset_for_an_unknown_address_sends_nothing,
            an_email_change_needs_both_addresses_to_confirm,
            the_old_address_can_cancel_an_email_change,
            signing_out_other_devices_keeps_this_one,
            one_account_cannot_revoke_or_see_another_accounts_sessions,
            closing_an_account_signs_out_and_logging_in_within_the_window_reopens_it,
            a_suspended_account_is_signed_out_and_cannot_sign_in_until_unsuspended,
            a_deleted_suspended_account_leaves_a_record_that_flags_a_new_sign_up,
            a_suspension_record_that_goes_takes_its_open_sign_up_flag,
            staff_reverse_pins_refuse_a_superseded_state,
            retention_deletes_a_closed_accounts_personal_data_after_the_window,
            a_provider_identity_links_once_per_account_and_provider_even_when_linked_at_once,
            an_export_holds_the_account_and_its_security_history_and_no_secrets,
            provider_signup_verify_login_and_logout_work_end_to_end,
            a_registered_address_signs_up_like_a_new_one_and_warns_its_owner_at_the_provider,
            a_wrong_password_and_an_unknown_address_look_alike_at_the_provider,
            a_provider_that_requires_its_own_verification_is_a_refused_sign_in_like_any_other,
            a_provider_that_does_not_require_verification_signs_an_unverified_person_in,
            a_provider_reset_works_once_and_signs_out_everywhere,
            a_provider_reset_for_an_unknown_address_sends_nothing,
            a_leftover_provider_user_is_replaced_and_a_verified_one_is_not,
            a_provider_outage_is_unavailable_and_a_lost_sign_up_answer_is_unknown,
            the_provider_checks_the_password_for_sensitive_actions_and_closing_deletes_its_user,
            password_and_email_changes_are_not_offered_while_the_provider_holds_them,
            an_operator_lookup_finds_an_account_by_exact_address_or_id_only,
            verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions,
            verifying_at_the_provider_replaces_its_password_and_a_refused_password_leaves_the_link,
            a_login_after_the_closing_window_does_not_reopen_the_account,
            a_login_that_read_the_clock_in_the_window_cannot_reopen_a_completing_account,
            closing_needs_a_fresh_proof_within_five_minutes,
            two_sign_ins_for_an_address_run_at_once_and_a_third_waits,
            a_data_check_holding_the_last_password_attempt_keeps_it_until_it_ends,
            a_sign_in_holding_the_last_password_attempt_keeps_it_until_it_ends,
            a_pass_closes_out_a_bounded_batch_and_the_next_pass_continues,
            a_provider_failure_keeps_one_account_and_the_pass_goes_on,
            provider_sign_up_takes_the_same_time_for_a_new_and_a_registered_address,
            local_passwords_are_refused_on_a_public_https_origin_unless_a_dev_flag_says_otherwise,
            a_second_provider_user_with_the_same_address_cannot_take_over_a_linked_account,
            a_slow_provider_reset_does_not_hold_up_the_mail_behind_it
        );
    };
    (@each $make:path; $($scenario:ident),+) => {
        $(
            #[test]
            fn $scenario() {
                let runtime = ::tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("test runtime");
                runtime.block_on(async {
                    let fixture = $make().await;
                    $crate::contract::$scenario(
                        $crate::contract::Fixture::store(&fixture),
                    )
                    .await;
                    $crate::contract::Fixture::finish(fixture).await;
                });
            }
        )+
    };
}
