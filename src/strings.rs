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

/// Every DRAFT string (for the approval list and a test that none slips into the approved set).
pub const DRAFTS: &[&str] = &[DRAFT_DIRECT_HINT, DRAFT_CHORD_HINT, DRAFT_REPORTED, DRAFT_REPORT_RETRY];
