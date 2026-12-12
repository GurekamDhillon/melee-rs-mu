//! Every word the plugin shows a player, in one place. `APPROVED` ones are on the owner's approved list (the Rust
//! client's ladder labels, Dec 6); `DRAFT` ones are proposals awaiting the owner's approval and must not ship as they
//! are. No sentence, tagline or explainer beyond these.

// ---- approved (owner, Dec 6: the Rust client's ladder labels and values) ----
pub const LADDER: &str = "Ladder";
pub const SIGNED_OUT: &str = "Signed out";
pub const SIGNED_IN: &str = "Signed in";
pub const IDLE: &str = "Idle";
pub const SEARCHING: &str = "Searching";
pub const COOLDOWN: &str = "Cooldown";
pub const RULESET: &str = "Ruleset";
pub const OFFLINE: &str = "Offline";
pub const ERROR: &str = "Error";
pub const MEMBERS_ONLY: &str = "Members only";
pub const NO_CODE: &str = "No code";
pub const IN_SET: &str = "In set";
pub const CODE_IN_USE: &str = "Code in use";
pub const OPPONENT_LEFT: &str = "Opponent left";
/// "Waiting on <name>"
pub const WAITING_ON: &str = "Waiting on";
/// "Matched <name> <code> m:ss"
pub const MATCHED: &str = "Matched";
pub const QUEUE: &str = "Queue";
pub const LEAVE_QUEUE: &str = "Leave queue";

// ---- DRAFT: awaiting the owner's approval ----
/// DRAFT: the hint when the opponent's code was put first under Online > Direct (outside practice).
pub const DRAFT_DIRECT_HINT: &str = "Online > Direct";
/// DRAFT: the strip's control hint on menus (hold Z, then D-pad Up queues / leaves).
pub const DRAFT_CHORD_HINT: &str = "Z + Up";
/// DRAFT: after a game's upload was taken by the site.
pub const DRAFT_REPORTED: &str = "Reported";
/// DRAFT: a game's upload failed and will be retried.
pub const DRAFT_REPORT_RETRY: &str = "Report pending";

// Approved by the owner on Dec 11: DRAFT_DIRECT_HINT, DRAFT_CHORD_HINT, DRAFT_REPORTED, DRAFT_REPORT_RETRY (the names
// stay as they are). Still DRAFT (Phase B, the Online menu rows):
/// DRAFT: the ladder's row in Melee's Online menu (Slippi page).
pub const DRAFT_LADDER_ROW: &str = "melee.rs Ladder";
/// DRAFT: the brackets' row in Melee's Online menu (Slippi page).
pub const DRAFT_BRACKETS_ROW: &str = "melee.rs Brackets";
/// DRAFT: the row hint's control, before the action label ("A: Queue", "A: Leave queue").
pub const DRAFT_ROW_PRESS: &str = "A:";
/// DRAFT: the brackets row's hint while there is no bracket set (the row is locked then).
pub const DRAFT_BRACKETS_CLOSED: &str = "Not open yet";

/// Every DRAFT string (for the approval list and a test that none slips into the approved set).
pub const DRAFTS: &[&str] = &[DRAFT_DIRECT_HINT, DRAFT_CHORD_HINT, DRAFT_REPORTED, DRAFT_REPORT_RETRY, DRAFT_LADDER_ROW,
    DRAFT_BRACKETS_ROW, DRAFT_ROW_PRESS, DRAFT_BRACKETS_CLOSED];
