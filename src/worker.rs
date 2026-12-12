//! The site thread: every ladder and network call is here, never on the game thread.
//!
//! The rule (design.md, "Threads"): the game thread never waits on the site. It only
//! * sends a [`Cmd`] down a channel ([`Worker::send`]: an mpsc send, never blocks), and
//! * reads the last [`View`] the worker published ([`Worker::try_view`]: `try_lock`, so a frame where the worker is
//!   writing the view just keeps the copy it had; lib.rs caches it in its state).
//!
//! The [`Client`] (the shared `melee_ladder` crate: TLS, the sign-in, the token refresh, the account and key files, the
//! queue calls, the signed upload) is made *inside* this thread from a plain [`Config`] and never leaves it: there is no
//! way for the game thread to reach it. Even the account file is first read here. During an online fight the game
//! thread sets `in_fight`: no poll and no upload starts then, and a running upload stops between its writes.

use crate::ladder::{self, auth, stage, Client, Config, Queue, Refusal, StageRule};
use melee_ladder::upload::{body_for_log, job_due, next_due_in, retry_later, upload_outcome, Job, UpOutcome};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const POLL_QUEUED: Duration = Duration::from_secs(3);
pub const POLL_MATCHED: Duration = Duration::from_secs(5);
pub const POLL_IDLE: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum Cmd {
    /// The browser sign-in (the Ladder row chosen while signed out).
    SignIn,
    Join,
    Leave,
    /// A finished game's replay to upload (the file is read on the worker thread).
    Upload { set_id: i64, game_no: i64, path: String, opponent_uid: String, opponent_code: String, end: &'static str },
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub signed_in: bool,
    /// A browser sign-in is waiting for its redirect.
    pub signing_in: bool,
    pub queue: Queue,
    /// The last refusal or failure as its label; cleared by the next success.
    pub fault: Option<&'static str>,
    /// The last upload: (set, game, taken).
    pub last_upload: Option<(i64, i64, bool)>,
}

impl Default for View {
    fn default() -> Self {
        View { signed_in: false, signing_in: false, queue: Queue::Idle, fault: None, last_upload: None }
    }
}

pub struct Worker {
    tx: Mutex<Sender<Cmd>>,
    view: Arc<Mutex<View>>,
    /// Set by the game thread: an online session runs that is not the set's (the poll says busy).
    pub busy: Arc<AtomicBool>,
    /// Set by the game thread: an online fight runs (no polls, no uploads then).
    pub in_fight: Arc<AtomicBool>,
    /// Set by [`Cmd::Stop`]: a sign-in waiting for the browser and a running upload end.
    stopping: Arc<AtomicBool>,
    pub polls: Arc<AtomicI32>,
}

impl Worker {
    /// Starts the thread. `config` is only data (no file is read and nothing is contacted on the caller's thread);
    /// `None`: signed out, nothing contacted.
    pub fn start(config: Option<Config>, log: fn(&str)) -> Worker {
        Self::spawn(config, log, false)
    }

    /// [`Self::start`], `in_fight` as given from the first instant (tests).
    fn spawn(config: Option<Config>, log: fn(&str), fighting: bool) -> Worker {
        let (tx, rx) = channel::<Cmd>();
        let view = Arc::new(Mutex::new(View::default()));
        let busy = Arc::new(AtomicBool::new(false));
        let in_fight = Arc::new(AtomicBool::new(fighting));
        let stopping = Arc::new(AtomicBool::new(false));
        let polls = Arc::new(AtomicI32::new(0));
        let w = Worker { tx: Mutex::new(tx), view: view.clone(), busy: busy.clone(), in_fight: in_fight.clone(), stopping: stopping.clone(), polls: polls.clone() };
        std::thread::Builder::new()
            .name("melee.rs site".into())
            .spawn(move || {
                // Once stopping, a call that was in flight ends quietly: no line in the game's log (it may be closing).
                let say = |t: &str| {
                    if !stopping.load(Ordering::Relaxed) {
                        log(t)
                    }
                };
                let run = std::panic::AssertUnwindSafe(|| run(config, rx, &view, &busy, &in_fight, &stopping, &polls, &say));
                if std::panic::catch_unwind(run).is_err() {
                    say("melee.rs: the site thread stopped (a panic); signed out until restart");
                    if let Ok(mut v) = view.lock() {
                        *v = View::default();
                    }
                }
            })
            .expect("a thread");
        w
    }

    /// Hand a command to the worker (game thread: never blocks on the site).
    pub fn send(&self, c: Cmd) {
        if matches!(c, Cmd::Stop) {
            self.stopping.store(true, Ordering::Relaxed);
        }
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(c);
        }
    }

    /// The worker's last view, or `None` when the worker is writing it right now (game thread: keep the last copy).
    pub fn try_view(&self) -> Option<View> {
        self.view.try_lock().ok().map(|v| v.clone())
    }
}

/// The worker thread's body (all of it on the worker thread).
#[allow(clippy::too_many_arguments)]
fn run(config: Option<Config>, rx: Receiver<Cmd>, view: &Mutex<View>, busy: &AtomicBool, in_fight: &AtomicBool, stopping: &AtomicBool, polls: &AtomicI32, log: &dyn Fn(&str)) {
    let Some(cfg) = config else {
        log("melee.rs: no site configured; signed out");
        while !matches!(rx.recv(), Ok(Cmd::Stop) | Err(_)) {}
        return;
    };
    let set = |f: &dyn Fn(&mut View)| {
        if let Ok(mut v) = view.lock() {
            f(&mut v)
        }
    };
    let fighting = || in_fight.load(Ordering::Relaxed);
    let stopped = || stopping.load(Ordering::Relaxed);
    log(&format!("melee.rs: site {}{}", cfg.base.host, if cfg.oidc.is_some() { "" } else { " (no sign-in configured)" }));
    // The client lives on this thread only (it holds the tokens).
    let mut client = Client::new(cfg.base, cfg.oidc, cfg.account_file);
    let stop_upload = || fighting() || stopped();
    let mut jobs: Vec<Job> = Vec::new();
    // Commands taken but not yet run: Join / Leave that came during a fight wait here for its end.
    let mut backlog: VecDeque<Cmd> = VecDeque::new();
    let mut deferred: Vec<Cmd> = Vec::new();
    let mut stage_seen: Option<(i64, StageRule)> = None;
    // `GET /me` with a stored sign-in: the first poll's job (it waits for a fight's end as polls do).
    let mut need_me = client.signed_in();
    let mut next_poll = Instant::now();
    loop {
        if stopped() {
            return;
        }
        if !fighting() {
            backlog.extend(deferred.drain(..));
        }
        let cmd = match backlog.pop_front() {
            Some(c) => Ok(c),
            None => {
                let now = Instant::now();
                // (during a fight due uploads wait: only the poll's 1 s tick wakes the thread then)
                let due = if fighting() { None } else { next_due_in(&jobs, now) };
                let wait = next_poll.saturating_duration_since(now).min(due.unwrap_or(Duration::MAX));
                rx.recv_timeout(wait)
            }
        };
        match cmd {
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(c @ (Cmd::Join | Cmd::Leave)) if fighting() => deferred.push(c),
            Ok(Cmd::SignIn) => {
                if client.signed_in() {
                    continue;
                }
                set(&|v| v.signing_in = true);
                log("melee.rs: sign-in started in the browser");
                // (the crate's errors never carry a token, a code or a verifier)
                match client.sign_in(&auth::open_browser, &stopped) {
                    Ok(()) => {
                        log("melee.rs: signed in");
                        need_me = true;
                    }
                    Err(e) => log(&format!("melee.rs: sign-in ended ({e})")),
                }
                // A second press while this one ran is not a new sign-in (no second browser).
                while let Ok(c) = rx.try_recv() {
                    if !matches!(c, Cmd::SignIn) {
                        backlog.push_back(c);
                    }
                }
                set(&|v| v.signing_in = false);
                next_poll = Instant::now();
            }
            Ok(Cmd::Join) => {
                let r = client.join();
                answered(&r, &set, log, "join");
                next_poll = Instant::now();
            }
            Ok(Cmd::Leave) => {
                let r = client.leave();
                answered(&r, &set, log, "leave");
                next_poll = Instant::now();
            }
            Ok(Cmd::Upload { set_id, game_no, path, opponent_uid, opponent_code, end }) => match std::fs::read(&path) {
                Ok(slp) => jobs.push(Job { set_id, slp, opp_uid: opponent_uid, opp_code: opponent_code, end, game_no, tries: 0, next_at: None }),
                Err(e) => {
                    log(&format!("melee.rs: replay of set {set_id} game {game_no} not read ({})", e.kind()));
                    set(&|v| v.last_upload = Some((set_id, game_no, false)));
                }
            },
            Err(RecvTimeoutError::Timeout) => {}
        }
        // Uploads first (none starts during a fight or after Stop), then the poll.
        let mut keep = Vec::new();
        for mut job in jobs.drain(..) {
            if stop_upload() || !job_due(&job, Instant::now()) {
                keep.push(job);
                continue;
            }
            let (s, g) = (job.set_id, job.game_no);
            match upload(&mut client, &job, &stop_upload) {
                // stopped by a fight (or Stop) before or while sending: not a try, again once it is over
                None => keep.push(job),
                Some((UpOutcome::Done, _)) => {
                    log(&format!("melee.rs: set {s} game {g} uploaded"));
                    set(&|v| v.last_upload = Some((s, g, true)));
                }
                Some((UpOutcome::Refused, why)) => {
                    log(&format!("melee.rs: set {s} game {g} refused by the site ({why})"));
                    set(&|v| v.last_upload = Some((s, g, false)));
                }
                Some((outcome @ (UpOutcome::NewKey | UpOutcome::Retry), why)) => {
                    if outcome == UpOutcome::NewKey {
                        client.forget_key();
                    }
                    retry_later(&mut job, Instant::now());
                    log(&format!("melee.rs: set {s} game {g} upload try {} failed ({why}); again later", job.tries));
                    set(&|v| v.last_upload = Some((s, g, false)));
                    keep.push(job);
                }
            }
        }
        jobs = keep;
        if Instant::now() < next_poll {
            continue;
        }
        if !client.signed_in() {
            set(&signed_out);
            next_poll = Instant::now() + POLL_IDLE;
            continue;
        }
        if fighting() {
            next_poll = Instant::now() + Duration::from_secs(1);
            continue;
        }
        if need_me {
            need_me = false;
            who_am_i(&mut client, &set, log);
        }
        // The poll is the presence (the site's ready check); `busy=1` while another online game runs.
        polls.fetch_add(1, Ordering::Relaxed);
        match client.queue(busy.load(Ordering::Relaxed)) {
            Ok(q) => {
                next_poll = Instant::now()
                    + match q {
                        Queue::Queued { .. } | Queue::Waiting(_) => POLL_QUEUED,
                        Queue::Matched(_) => POLL_MATCHED,
                        _ => POLL_IDLE,
                    };
                log_stage(&q, &mut stage_seen, log);
                set(&|v| {
                    v.signed_in = true;
                    v.queue = q.clone();
                    v.fault = None;
                });
            }
            Err(r) => {
                next_poll = Instant::now() + POLL_IDLE;
                if let Refusal::Offline(e) = &r {
                    log(&format!("melee.rs: queue status: {e}"));
                }
                fault(&r, &set);
            }
        }
    }
}

/// Signed out (a revoked sign-in, a 401 the refresh could not fix): nothing of the old account's queue is kept, so no
/// set is dialed or counted for it.
fn signed_out(v: &mut View) {
    v.signed_in = false;
    v.queue = Queue::Idle;
}

/// A refusal into the view: its label; signed out clears the queue.
fn fault(r: &Refusal, set: SetView) {
    let label = ladder::label(r);
    let out = *r == Refusal::SignedOut;
    set(&|v| {
        v.fault = Some(label);
        if out {
            signed_out(v);
        }
    });
}

/// The worker's writer of the view (a change under the view's lock, held only for the change).
type SetView<'a> = &'a dyn Fn(&dyn Fn(&mut View));

/// `GET /ladder/api/me` after a sign-in (and at start with a stored one): the queue as the site has it.
fn who_am_i(client: &mut Client, set: SetView, log: &dyn Fn(&str)) {
    match client.me() {
        Ok(me) => {
            log(&format!("melee.rs: account {}{}", me.account_id, if me.code.is_some() { "" } else { " (no Slippi code linked)" }));
            set(&|v| {
                v.signed_in = true;
                v.queue = me.queue.clone();
                v.fault = None;
            });
        }
        Err(r) => {
            log(&format!("melee.rs: account: {r}"));
            fault(&r, set);
        }
    }
}

fn answered(r: &Result<(), Refusal>, set: SetView, log: &dyn Fn(&str), what: &str) {
    match r {
        Ok(()) => set(&|v| v.fault = None),
        Err(e) => {
            log(&format!("melee.rs: {what}: {e}"));
            fault(e, set);
        }
    }
}

/// The set's stage rule (`Matched.stage`) in MU's log whenever it changes: MU players pick on the site's set page, so
/// the plugin only follows it (no names or codes in the line).
fn log_stage(q: &Queue, seen: &mut Option<(i64, StageRule)>, log: &dyn Fn(&str)) {
    let now = auth::now_unix();
    match q {
        Queue::Matched(m) => match &m.stage {
            Some(r) if seen.as_ref() != Some(&(m.set_id, r.clone())) => {
                log(&format!("melee.rs: set {} stage {}", m.set_id, stage::describe(r, now)));
                *seen = Some((m.set_id, r.clone()));
            }
            Some(_) => {}
            None => *seen = None,
        },
        _ => *seen = None,
    }
}

/// One try of a game's signed upload: the install key (made and registered on first use, kept beside the account
/// file), then `POST /ladder/api/games`. The outcome and a reason for the log (never a token); `None` when `stop()`
/// said so before anything was sent or while sending (a fight began, or Stop): not a try.
fn upload(client: &mut Client, job: &Job, stop: &dyn Fn() -> bool) -> Option<(UpOutcome, String)> {
    if stop() {
        return None;
    }
    let key = match client.install_key(ladder::KEY_LABEL) {
        Ok(k) => k,
        // a site refusal of the key (not a member, ...) is the game's refusal too; a 401 or no answer: later
        Err(Refusal::Status(s, code)) => return Some((upload_outcome(s, code.as_deref()), format!("install key: HTTP {s} {}", code.as_deref().unwrap_or("-")))),
        Err(r) => return Some((UpOutcome::Retry, format!("install key: {r}"))),
    };
    if stop() {
        return None;
    }
    match client.upload_game(&key, job, stop) {
        Ok(u) => {
            let code = melee_ladder::api::parse(&u.body).ok().and_then(|j| melee_ladder::client::refusal_code(Some(&j)));
            Some((upload_outcome(u.status, code.as_deref()), format!("HTTP {}: {}", u.status, body_for_log(&u.body))))
        }
        Err(e) if e.starts_with(melee_ladder::api::UPLOAD_STOPPED) => None,
        Err(e) => Some((UpOutcome::Retry, e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// The rule's other half: while the game says a fight runs, the worker sends nothing at all (no poll, no join, no
    /// upload, not even `/me`); everything goes once the fight is over.
    #[test]
    fn nothing_reaches_the_site_during_a_fight() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut req = Vec::new();
                let mut b = [0u8; 4096];
                let head_end = loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    req.extend_from_slice(&b[..n]);
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(i + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                let len: usize = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                while req.len() < head_end + len {
                    let n = s.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&b[..n]);
                }
                let line = head.lines().next().unwrap_or("").to_string();
                let (status, body) = if line.starts_with("GET /ladder/api/me ") {
                    ("200 OK", r#"{"account_id":1,"name":"T","code":null,"queue":{"state":"idle"}}"#)
                } else if line.starts_with("GET /ladder/api/queue") {
                    ("200 OK", r#"{"state":"queued","joined_at":1}"#)
                } else if line.starts_with("POST /ladder/api/keys ") {
                    ("200 OK", r#"{"id":3}"#)
                } else if line.starts_with("POST /ladder/api/games ") {
                    ("200 OK", r#"{"state":"pending"}"#)
                } else {
                    ("204 No Content", "")
                };
                s2.lock().unwrap().push(line);
                let _ = s.write_all(format!("HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        let dir = std::env::temp_dir().join(format!("melee_rs_worker_fight_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let account = dir.join("ladder-account.json");
        let acc = auth::Account { refresh_token: String::new(), access_token: "test-header.test-payload-0123.sig".into(), id_token: String::new(), expires_at: auth::now_unix() + 3600 };
        auth::save_at(&account, &acc).unwrap();
        let replay = dir.join("g.slp");
        std::fs::write(&replay, b"slp").unwrap();

        fn quiet(_: &str) {}
        let w = Worker::spawn(Config::loopback(&port.to_string(), account), quiet, true);
        w.send(Cmd::Join);
        w.send(Cmd::Upload { set_id: 7, game_no: 1, path: replay.to_string_lossy().into_owned(), opponent_uid: "u".into(), opponent_code: "AB#1".into(), end: "game" });
        std::thread::sleep(Duration::from_millis(1500));
        assert!(seen.lock().unwrap().is_empty(), "nothing during the fight: {:?}", seen.lock().unwrap());
        assert_eq!(w.polls.load(Ordering::Relaxed), 0);

        w.in_fight.store(false, Ordering::Relaxed);
        let end = Instant::now() + Duration::from_secs(10);
        while !(w.try_view().is_some_and(|v| v.last_upload == Some((7, 1, true)) && v.queue == Queue::Queued { joined_at: 1 })) {
            assert!(Instant::now() < end, "after the fight: {:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        let seen = seen.lock().unwrap().clone();
        for want in ["POST /ladder/api/queue ", "POST /ladder/api/keys ", "POST /ladder/api/games ", "GET /ladder/api/me ", "GET /ladder/api/queue "] {
            assert!(seen.iter().any(|l| l.starts_with(want)), "{want}: {seen:?}");
        }
        w.send(Cmd::Stop);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
