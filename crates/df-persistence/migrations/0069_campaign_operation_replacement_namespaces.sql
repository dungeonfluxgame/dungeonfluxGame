-- Play now's replacement binding (the lobby an operation closes, the adventure it asks for and the
-- campaign it made) and the lobby it opened are recorded as operation receipts, so the receipt
-- table admits their two namespaces beside the original two.
ALTER TABLE campaigns.campaign_operation DROP CONSTRAINT campaign_operation_namespace_check;
ALTER TABLE campaigns.campaign_operation ADD CONSTRAINT campaign_operation_namespace_check
    CHECK (namespace IN ('create_campaign', 'accept_invitation',
                         'play_now_replacement', 'play_now_replacement_opened'));
