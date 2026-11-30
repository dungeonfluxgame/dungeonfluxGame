-- Hosted play stays Mature (planning/pre-combat-play.md: "content rating stays mature"). Existing
-- campaigns of the shipped adventures that were saved as Gentle or Standard become Mature (those
-- adventures all allow it), and Mature is the default rating of a new row. Other adventure kinds
-- are left as they are: the service refuses to open or start a table for a campaign the catalog
-- no longer admits (CampaignService::open_lobby and start_session).
UPDATE campaigns.campaign SET content_rating = 'mature'
    WHERE content_rating <> 'mature'
      AND adventure_kind IN ('explore', 'story-quests', 'town-to-tomb', 'painters-day');
ALTER TABLE campaigns.campaign ALTER COLUMN content_rating SET DEFAULT 'mature';
