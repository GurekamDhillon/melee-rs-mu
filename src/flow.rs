//! The in-game ladder flow, pure: what the game says (scene, online session, a game's report, its replay on disk) and
//! what the site says (the queue status) in; what to do out (dial Slippi Direct, upload a game, what the strip shows).
//! No I/O here: lib.rs carries the actions out, the worker (worker.rs) talks to the site.
//!
//! MVP rules (design.md, phase 1):
//! * Matched to a ladder set (or a bracket set the site says Direct can play): dial the opponent's code once per set,
//!   and again after a game when the set goes on and no online session is up (the next game).
//! * Never while another online session runs (Unranked, someone else's Direct): the worker's polls say busy then, and
//!   the site's ready check waits.
//! * A Direct game against that set's opponent: its report is kept until its replay is on disk, then uploaded (the
//!   signed `POST /ladder/api/games`): set, game number, the opponent's uid and code as matchmaking gave them, the end.
//! * The ladder's stage rule (`Matched.stage`): MU players pick on the site's set page; the plugin shows the pick's
//!   clock while a pick is open (data only, no word) and the worker logs the rule's state. Picking in game, the
//!   bracket procedure, live push: later phases.

use crate::ladder::{Matched, Queue};
use crate::strings as s;

/// Slippi's online mode for Direct (`online_mode()`).
pub const MODE_DIRECT: i32 = 2;

/// One finished game as the plugin keeps it (from `MuGameResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub online_mode: i32,
    pub winner: i32,
    pub end_method: i32,
    pub lras: i32,
    pub local_port: i32,
    /// The opponent's (uid, code), from matchmaking: the first present port that is not ours.
    pub opponent_uid: String,
    pub opponent_code: String,
}

impl Game {
    /// The upload's `-End`: Slippi's report says a disconnect with winner -3 and a connected desync with -2.
    pub fn end(&self) -> &'static str {
        match self.winner {
            -3 => "left",
            -2 => "desync",
            _ => "game",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// `direct_connect(code)`.
    Dial(String),
    /// `direct_cancel()`.
    CancelDial,
    /// Upload this replay for the set's game.
    Upload { set_id: i64, game_no: i64, path: String, opponent_uid: String, opponent_code: String, end: &'static str },
}

#[derive(Default, Debug)]
pub struct Flow {
    /// The set dialed for, and the game number the next upload takes.
    set: Option<i64>,
    next_game: i64,
    /// Dialed and not yet in a game (so a second dial waits for this one).
    dial_open: bool,
    /// The last game against the set's opponent, waiting for its replay.
    pending: Option<(i64, i64, Game)>,
    /// The online session as of the last tick.
    was_online: i32,
    /// The direct_connect answer (MU_DIRECT_*), for the strip's hint.
    pub dial_answer: i32,
}

impl Flow {
    pub fn new() -> Flow {
        Flow { was_online: -1, ..Default::default() }
    }

    fn ladder_set(q: &Queue) -> Option<&Matched> {
        match q {
            // A bracket set whose ruleset Slippi Direct cannot play is not dialed (the site shows "Slippi Direct: No").
            Queue::Matched(m) if m.ruleset.as_ref().is_none_or(|r| r.direct_can_play()) => Some(m),
            _ => None,
        }
    }

    /// Whether the worker's poll should say busy: an online session runs that is not this set's Direct.
    pub fn busy(&self, online_mode: i32) -> bool {
        online_mode >= 0 && !(online_mode == MODE_DIRECT && self.set.is_some())
    }

    /// Once a frame, outside online fights.
    pub fn tick(&mut self, q: &Queue, online_mode: i32) -> Vec<Action> {
        let mut out = Vec::new();
        let set = Self::ladder_set(q);
        match (set, self.set) {
            (Some(m), cur) if cur != Some(m.set_id) => {
                // A new set: its first game number from the site's score.
                self.set = Some(m.set_id);
                self.next_game = m.wins[0] + m.wins[1] + 1;
                self.dial_open = false;
                self.pending = None;
            }
            (None, Some(_)) => {
                // The set is over (or gone): stop what was dialed.
                self.set = None;
                if self.dial_open {
                    out.push(Action::CancelDial);
                }
                self.dial_open = false;
            }
            _ => {}
        }
        if online_mode >= 0 {
            self.dial_open = false; // the dial became a session (or another session runs)
        }
        if let (Some(m), true) = (set, online_mode < 0 && !self.dial_open) {
            out.push(Action::Dial(m.opponent_code.clone()));
            self.dial_open = true;
        }
        self.was_online = online_mode;
        out
    }

    /// A game's report (`game_ended`). Kept when it is this set's Direct game against its opponent.
    pub fn game_ended(&mut self, q: &Queue, g: Game) {
        let Some(m) = Self::ladder_set(q) else { return };
        if g.online_mode != MODE_DIRECT || !g.opponent_code.eq_ignore_ascii_case(&m.opponent_code) {
            return;
        }
        self.pending = Some((m.set_id, self.next_game, g));
        self.next_game += 1;
    }

    /// Dial the set's opponent again on the next tick (the Brackets row chosen while its set waits for a game).
    pub fn redial(&mut self) {
        self.dial_open = false;
    }

    /// A game is waiting for its replay.
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// A replay on disk (`replay_saved`): the upload of the game waiting for it.
    pub fn replay_saved(&mut self, path: &str) -> Option<Action> {
        let (set_id, game_no, g) = self.pending.take()?;
        Some(Action::Upload { set_id, game_no, path: path.to_string(), opponent_uid: g.opponent_uid.clone(), opponent_code: g.opponent_code.clone(), end: g.end() })
    }
}

/// The stage pick's clock (`m:ss` to the site's random pick) while the set's loser picks on the site's set page.
pub fn pick_clock(m: &Matched, now: i64) -> Option<String> {
    let secs = m.stage.as_ref()?.secs_left(now)?;
    Some(format!("{}:{:02}", secs / 60, secs % 60))
}

/// The strip's line (labels and data only). `now`: unix seconds (the pick's clock).
pub fn status_line(signed_in: bool, q: &Queue, dial_answer: i32, online_mode: i32, fault: Option<&str>, now: i64) -> String {
    if let Some(f) = fault {
        return format!("{} · {f}", s::LADDER);
    }
    if !signed_in {
        return format!("{} · {}", s::LADDER, s::SIGNED_OUT);
    }
    let body = match q {
        Queue::Idle => format!("{} · {}", s::IDLE, s::DRAFT_CHORD_HINT),
        Queue::Queued { .. } => s::SEARCHING.to_string(),
        Queue::Cooldown { .. } => s::COOLDOWN.to_string(),
        Queue::Waiting(w) => format!("{} {}", s::WAITING_ON, w.opponent),
        Queue::Matched(m) => {
            let mut t = format!("{} {} {} {}-{}", s::MATCHED, m.opponent, m.opponent_code, m.wins[0], m.wins[1]);
            if let Some(c) = pick_clock(m, now) {
                t = format!("{t} · {c}");
            }
            if m.ruleset.as_ref().is_some_and(|r| !r.direct_can_play()) {
                t = format!("{t} · {}", s::RULESET);
            } else if dial_answer == crate::abi::MU_DIRECT_SUGGESTED && online_mode < 0 {
                t = format!("{t} · {}", s::DRAFT_DIRECT_HINT);
            }
            t
        }
    };
    format!("{} · {body}", s::LADDER)
}

/// What choosing the Ladder row does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPress {
    /// Signed out: the browser sign-in.
    SignIn,
    Join,
    Leave,
    Nothing,
}

/// The Ladder row in Melee's Online menu: its hint (ASCII: the game letters only that; labels and data only) and what
/// choosing it does. Signed out: sign in (the browser); Idle or Cooldown: queue; Queued: leave.
pub fn ladder_row(signed_in: bool, q: &Queue, dial_answer: i32, online_mode: i32, fault: Option<&str>, now: i64) -> (String, RowPress) {
    if let Some(f) = fault {
        let press = if !signed_in {
            RowPress::SignIn
        } else if matches!(q, Queue::Idle) {
            RowPress::Join
        } else {
            RowPress::Nothing
        };
        return (f.to_string(), press);
    }
    if !signed_in {
        return (s::SIGNED_OUT.to_string(), RowPress::SignIn);
    }
    match q {
        Queue::Idle => (format!("{} - {} {}", s::IDLE, s::DRAFT_ROW_PRESS, s::QUEUE), RowPress::Join),
        Queue::Cooldown { .. } => (format!("{} - {} {}", s::COOLDOWN, s::DRAFT_ROW_PRESS, s::QUEUE), RowPress::Join),
        Queue::Queued { .. } => (format!("{} - {} {}", s::SEARCHING, s::DRAFT_ROW_PRESS, s::LEAVE_QUEUE), RowPress::Leave),
        Queue::Waiting(w) => (format!("{} {}", s::WAITING_ON, w.opponent), RowPress::Nothing),
        Queue::Matched(m) if m.event.is_some() => (s::IN_SET.to_string(), RowPress::Nothing),
        Queue::Matched(m) => {
            let mut t = format!("{} {} {} {}-{}", s::MATCHED, m.opponent, m.opponent_code, m.wins[0], m.wins[1]);
            if let Some(c) = pick_clock(m, now) {
                t = format!("{t} - {c}");
            }
            if m.ruleset.as_ref().is_some_and(|r| !r.direct_can_play()) {
                t = format!("{t} - {}", s::RULESET);
            } else if dial_answer == crate::abi::MU_DIRECT_SUGGESTED && online_mode < 0 {
                t = format!("{t} - {}", s::DRAFT_DIRECT_HINT);
            }
            (t, RowPress::Nothing)
        }
    }
}

/// The Brackets row: enabled only while the site has this player in a bracket set (presence's `event`), its hint that
/// set: the event's name, the opponent, the score. Choosing it dials the opponent again. Otherwise locked.
pub fn brackets_row(q: &Queue) -> (String, bool) {
    match q {
        Queue::Matched(m) if m.event.is_some() => (
            format!("{}: {} {} {}-{}", m.event.as_deref().unwrap_or_default(), m.opponent, m.opponent_code, m.wins[0], m.wins[1]),
            true,
        ),
        _ => (s::DRAFT_BRACKETS_CLOSED.to_string(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ladder::{stage, Ruleset, StageRule};

    fn matched(set_id: i64, wins: [i64; 2]) -> Queue {
        Queue::Matched(Matched {
            set_id,
            opponent: "Bo".into(),
            opponent_code: "BO#2".into(),
            best_of: 3,
            wins,
            ruleset: Some(Ruleset { best_of: 3, stocks: 4, timer_secs: 480, legal_stages: vec![2, 3, 8, 28, 31, 32] }),
            event: None,
            rejoin: None,
            procedure: None,
            stage: None,
        })
    }
    fn game(code: &str, winner: i32) -> Game {
        Game { online_mode: MODE_DIRECT, winner, end_method: 2, lras: -1, local_port: 0, opponent_uid: "uidB".into(), opponent_code: code.into() }
    }

    #[test]
    fn dials_once_per_set_and_again_between_games() {
        let mut f = Flow::new();
        assert!(f.tick(&Queue::Queued { joined_at: 1 }, -1).is_empty());
        let q = matched(7, [0, 0]);
        assert_eq!(f.tick(&q, -1), vec![Action::Dial("BO#2".into())]);
        assert!(f.tick(&q, -1).is_empty(), "no second dial while the first is open");
        assert!(f.tick(&q, MODE_DIRECT).is_empty(), "in the session");
        assert!(!f.busy(MODE_DIRECT), "the set's own Direct is not busy");
        // the game ends, the session ends: dial for the next game
        assert_eq!(f.tick(&q, -1), vec![Action::Dial("BO#2".into())]);
    }

    #[test]
    fn never_dials_over_another_session() {
        let mut f = Flow::new();
        let q = matched(7, [0, 0]);
        assert!(f.tick(&q, 1).is_empty(), "Unranked is running");
        assert!(f.busy(1));
        assert_eq!(f.tick(&q, -1), vec![Action::Dial("BO#2".into())]);
    }

    #[test]
    fn a_set_ruleset_direct_cannot_play_is_not_dialed() {
        let mut f = Flow::new();
        let Queue::Matched(mut m) = matched(9, [0, 0]) else { unreachable!() };
        m.ruleset.as_mut().unwrap().stocks = 3;
        assert!(f.tick(&Queue::Matched(m), -1).is_empty());
    }

    #[test]
    fn set_over_cancels_an_open_dial() {
        let mut f = Flow::new();
        f.tick(&matched(7, [0, 0]), -1);
        assert_eq!(f.tick(&Queue::Idle, -1), vec![Action::CancelDial]);
        assert!(f.tick(&Queue::Idle, -1).is_empty());
    }

    #[test]
    fn a_game_against_the_opponent_uploads_once_its_replay_is_on_disk() {
        let mut f = Flow::new();
        let q = matched(7, [1, 0]);
        f.tick(&q, -1);
        f.game_ended(&q, game("bo#2", 0));
        assert_eq!(
            f.replay_saved("C:/r/Game_1.slp"),
            Some(Action::Upload { set_id: 7, game_no: 2, path: "C:/r/Game_1.slp".into(), opponent_uid: "uidB".into(), opponent_code: "bo#2".into(), end: "game" })
        );
        assert_eq!(f.replay_saved("C:/r/other.slp"), None, "one replay per game");
        f.game_ended(&q, game("BO#2", -3));
        let Some(Action::Upload { game_no, end, .. }) = f.replay_saved("C:/r/Game_2.slp") else { panic!() };
        assert_eq!((game_no, end), (3, "left"));
    }

    #[test]
    fn games_against_someone_else_are_not_uploaded() {
        let mut f = Flow::new();
        let q = matched(7, [0, 0]);
        f.tick(&q, -1);
        f.game_ended(&q, game("XX#9", 0));
        let mut unranked = game("BO#2", 0);
        unranked.online_mode = 1;
        f.game_ended(&q, unranked);
        assert_eq!(f.replay_saved("C:/r/a.slp"), None);
    }

    #[test]
    fn strip_uses_labels_only() {
        assert_eq!(status_line(false, &Queue::Idle, 0, -1, None, 0), "Ladder · Signed out");
        assert_eq!(status_line(true, &Queue::Queued { joined_at: 0 }, 0, -1, None, 0), "Ladder · Searching");
        assert_eq!(status_line(true, &matched(7, [1, 0]), 2, -1, None, 0), "Ladder · Matched Bo BO#2 1-0 · Online > Direct");
        assert_eq!(status_line(true, &Queue::Idle, 0, -1, Some("Members only"), 0), "Ladder · Members only");
    }

    #[test]
    fn ladder_row_queues_and_leaves() {
        assert_eq!(ladder_row(true, &Queue::Idle, 0, -1, None, 0), ("Idle - A: Queue".into(), RowPress::Join));
        assert_eq!(ladder_row(true, &Queue::Queued { joined_at: 0 }, 0, -1, None, 0), ("Searching - A: Leave queue".into(), RowPress::Leave));
        assert_eq!(ladder_row(true, &Queue::Cooldown { until: 9 }, 0, -1, None, 0).1, RowPress::Join);
        assert_eq!(ladder_row(false, &Queue::Idle, 0, -1, None, 0), (s::SIGNED_OUT.into(), RowPress::SignIn));
        assert_eq!(ladder_row(false, &Queue::Idle, 0, -1, Some(s::OFFLINE), 0).1, RowPress::SignIn);
        let (t, p) = ladder_row(true, &matched(7, [1, 0]), crate::abi::MU_DIRECT_SUGGESTED, -1, None, 0);
        assert_eq!((t.as_str(), p), ("Matched Bo BO#2 1-0 - Online > Direct", RowPress::Nothing));
        assert!(t.is_ascii() && t.len() <= 60);
    }

    #[test]
    fn brackets_row_only_with_a_bracket_set() {
        assert_eq!(brackets_row(&Queue::Idle), (s::DRAFT_BRACKETS_CLOSED.into(), false));
        assert!(!brackets_row(&matched(7, [0, 0])).1);
        let mut q = matched(7, [1, 1]);
        if let Queue::Matched(m) = &mut q {
            m.event = Some("Weekly 12".into());
        }
        assert_eq!(brackets_row(&q), ("Weekly 12: Bo BO#2 1-1".into(), true));
        assert_eq!(ladder_row(true, &q, 0, -1, None, 0).0, s::IN_SET);
    }

    /// The ladder's stage rule (877ce72's `random_then_loser_picks`): the loser's pick shows its clock (data only) on
    /// the strip and the row; game 1 or a chosen stage shows nothing more, and Direct is still pre-filled.
    #[test]
    fn the_stage_pick_shows_its_clock() {
        let Queue::Matched(mut m) = matched(7, [1, 1]) else { unreachable!() };
        let pick = StageRule { rule: stage::RULE.into(), rev: 6, game: 3, chosen: None, picker: Some(stage::Picker::Me), deadline: Some(1090), excluded: vec![32] };
        m.stage = Some(pick.clone());
        let q = Queue::Matched(m.clone());
        assert_eq!(status_line(true, &q, 2, -1, None, 1000), "Ladder · Matched Bo BO#2 1-1 · 1:30 · Online > Direct");
        assert_eq!(ladder_row(true, &q, 2, -1, None, 1000).0, "Matched Bo BO#2 1-1 - 1:30 - Online > Direct");
        assert_eq!(status_line(true, &q, 2, -1, None, 2000), "Ladder · Matched Bo BO#2 1-1 · 0:00 · Online > Direct", "never negative");
        m.stage = Some(StageRule { chosen: Some(8), picker: None, deadline: None, excluded: vec![], ..pick });
        assert_eq!(status_line(true, &Queue::Matched(m.clone()), 2, -1, None, 1000), "Ladder · Matched Bo BO#2 1-1 · Online > Direct");
        // the rule never changes what is dialed
        let mut f = Flow::new();
        assert_eq!(f.tick(&Queue::Matched(m), -1), vec![Action::Dial("BO#2".into())]);
    }
}
