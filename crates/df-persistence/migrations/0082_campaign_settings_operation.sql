-- A change to a campaign's settings made under an operation id is recorded as an operation
-- receipt in the same transaction, under the campaign row lock, so a retry of a change that was
-- applied (or one that a later change has since replaced) answers as it did and applies nothing.
ALTER TABLE campaigns.campaign_operation DROP CONSTRAINT campaign_operation_namespace_check;
ALTER TABLE campaigns.campaign_operation ADD CONSTRAINT campaign_operation_namespace_check
    CHECK (namespace IN ('create_campaign', 'accept_invitation',
                         'play_now_replacement', 'play_now_replacement_opened',
                         'change_settings'));
