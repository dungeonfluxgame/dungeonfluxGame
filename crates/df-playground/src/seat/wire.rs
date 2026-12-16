//! The bodies and replies of the player routes (`path::PLAY_ROOM` to `path::PLAY_SEAT_ACTION`),
//! shared by the host that answers them and the phone that reads them, so neither can drift.
//!
//! Every reply travels in the dev envelope (`dev_reply::DevReply`); a refusal's `error` is the
//! host's typed seat error, of which the phone reads the tag (`SeatErrorKind`). Nothing here
//! carries a seat key or its hash: the key travels only in `path::SEAT_KEY_HEADER`.

mod actions;
mod errors;
mod hero;
mod host;
mod join;
mod view;

pub use actions::{
    CastDone, ClueCombineReply, ClueCombineRequest, ClueDeleteReply, ClueDeleteRequest,
    ClueIllustrateReply, ClueIllustrateRequest, ClueRestoreReply, ClueRestoreRequest, LobbyStep,
    PLAY_SEAT_CLUES_COMBINE, PLAY_SEAT_CLUES_DELETE, PLAY_SEAT_CLUES_ILLUSTRATE,
    PLAY_SEAT_CLUES_RESTORE, PendingRoll, SeatAction, SeatCheck, SeatIntentReply, SeatOutcome,
    SeatRoll, SeatRolled,
};
pub use errors::{
    CastErrorKind, RollTapErrorKind, SEAT_TROUBLE_WORDS, SeatActionErrorKind, SeatErrorKind,
    SeatReply,
};
pub use hero::{
    CarriedItem, ChronicleDecision, HeroAccountLinkRequest, HeroCard, HeroCarryOver,
    HeroChronicleEntry, HeroDeleteRequest, HeroExportRequest, HeroImportRequest, HeroPassportReply,
    HeroRenameRequest, HeroesReply, MAX_HERO_CHRONICLE_ENTRIES, PendingChronicleOffer,
    SeatHeroAbility, SeatHeroProfile, TableHero,
};
pub use host::{
    HostChoice, HostClaimReply, HostClaimRequest, HostStep, PLAY_SEAT_VISUAL_MODE,
    RoomPrivacyReply, RoomPrivacyRequest, SavedAdventureSummary, StoryDraft, StoryOffers,
    StoryState, TvScreen, VisualModeReply, VisualModeRequest,
};
pub use join::{
    CodeCheck, CodeTaken, FriendCard, HelloReply, JoinRequest, JoinStatus, PlayerKind, RoomReply,
    RoomState, SAID_TIME_SHIFT, SEAT_KEY_DIGITS, SeatCard, hex_digits, is_seat_key,
};
pub use view::{
    AnsweredBy, AskKind, DayEnd, PoolContributeRequest, PoolContributor, SayKind, SeatAsk,
    SeatPollDecision, SeatStory, SeatStt, SeatThought, SeatView, SessionPoolSummary,
    SessionPoolView, StoryLine, SuggestedLine, TablePlayer, TableStage,
    seat_background_poll_decision, seat_poll_wait_ms,
};
