//! The melee.rs site as the plugin reaches it, through the shared `melee_ladder` crate (the game's own ladder client:
//! rust/melee_ladder in GurekamDhillon/melee). This file only says *which* site, *which* native app and *where* the
//! sign-in is kept, and maps the crate's refusals to the plugin's labels. Every call itself is the crate's
//! (`melee_ladder::client::Client`), made on the worker thread only (worker.rs).
//!
//! * Site: STAGING by default for now ([`DEFAULT_SITE`], one line to switch); `MELEE_RS_SITE=production` or
//!   `staging` in the game's environment overrides it. Tests: a loopback mock on 127.0.0.1 ([`Base::loopback`]).
//! * Sign-in: the site's Zitadel as a native app (PKCE in the system browser, redirect to 127.0.0.1), with the same
//!   issuer, client id and project id as the game's launchers; `MELEE_LADDER_ISSUER`, `MELEE_LADDER_CLIENT_ID` and
//!   `MELEE_LADDER_PROJECT_ID` in the environment win (the crate's [`Oidc::configured_with`]).
//! * Storage: the crate's [`auth::account_path`] (`%APPDATA%\melee-rs\ladder-account.json`, `ladder-key.json` beside
//!   it), the same files the game uses, so one sign-in covers both (design.md, "Auth and storage").

pub use melee_ladder::api::Base;
pub use melee_ladder::auth::{self, Oidc};
pub use melee_ladder::client::{Client, Refusal};
pub use melee_ladder::queue::{Matched, Queue, Ruleset, Waiting};
pub use melee_ladder::stage::{self, StageRule};
use std::path::PathBuf;

/// Which melee.rs site a release build talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    /// `https://bracket.gsd.sh` (the staging site).
    Staging,
    /// `https://melee.rs` ([`Base::real`]).
    Production,
}

/// The site when nothing overrides it. STAGING for now; production is `Site::Production` here.
pub const DEFAULT_SITE: Site = Site::Staging;

/// The staging site's host.
pub const STAGING_HOST: &str = "bracket.gsd.sh";

/// The native app's built-in values (the game's launchers': ~/melee-play/livepush/opponent.sh). Public client ids,
/// not secrets (PKCE has no client secret).
pub const ISSUER: &str = "https://auth.gsd.sh";
pub const CLIENT_ID: &str = "402799602538983427";
pub const PROJECT_ID: &str = "399827040758411267";

/// The install key's label on the site's key list.
pub const KEY_LABEL: &str = "Melee Unlocked";

impl Site {
    /// `MELEE_RS_SITE` (`production` / `staging`), else [`DEFAULT_SITE`].
    pub fn configured(env: Option<&str>) -> Site {
        match env.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("production") | Some("prod") | Some("melee.rs") => Site::Production,
            Some("staging") => Site::Staging,
            _ => DEFAULT_SITE,
        }
    }

    pub fn base(self) -> Base {
        match self {
            Site::Staging => Base { secure: true, host: STAGING_HOST.into(), port: 443 },
            Site::Production => Base::real(),
        }
    }
}

/// The native app: the environment's values, else the built-in ones above.
pub fn oidc() -> Result<Oidc, String> {
    Oidc::configured_with(&|key| {
        match key {
            "ladder_issuer" => Some(ISSUER),
            "ladder_client_id" => Some(CLIENT_ID),
            "ladder_project_id" => Some(PROJECT_ID),
            _ => None,
        }
        .map(str::to_string)
    })
}

/// What the worker builds its [`Client`] from (on its own thread: nothing here touches the disk or the network).
#[derive(Clone, Debug)]
pub struct Config {
    pub base: Base,
    /// `None`: no sign-in (the tests' loopback site; a stored account's token is still used).
    pub oidc: Option<Oidc>,
    pub account_file: PathBuf,
}

impl Config {
    /// The real site ([`Site::configured`]), the native app and the shared account file. `None` without a per-user
    /// config folder (then the plugin stays signed out).
    pub fn real() -> Option<Config> {
        let site = Site::configured(std::env::var("MELEE_RS_SITE").ok().as_deref());
        Some(Config { base: site.base(), oidc: oidc().ok(), account_file: auth::account_path()? })
    }

    /// A loopback test site (`<port>`, `127.0.0.1:<port>` or `http://127.0.0.1:<port>`) and a test account file. Plain
    /// http goes to 127.0.0.1 only: any other host is refused here (and by the crate).
    pub fn loopback(spec: &str, account_file: PathBuf) -> Option<Config> {
        Some(Config { base: Base::loopback(loopback_port(spec)?), oidc: None, account_file })
    }
}

/// The port of a loopback site spec: `<port>`, `127.0.0.1:<port>`, `http://127.0.0.1:<port>[/]`.
pub fn loopback_port(spec: &str) -> Option<u16> {
    let s = spec.trim().trim_start_matches("http://").trim_end_matches('/');
    let port = match s.rsplit_once(':') {
        Some(("127.0.0.1", p)) => p,
        Some(_) => return None,
        None => s,
    };
    port.parse::<u16>().ok().filter(|p| *p != 0)
}

/// A refusal's `code` (`{"error", "code"}`) as the strip's label (the approved values).
pub fn refusal_label(code: Option<&str>) -> &'static str {
    use crate::strings::*;
    match code {
        Some("not_member") => MEMBERS_ONLY,
        Some("no_code") | Some("bad_code") => NO_CODE,
        Some("in_set") | Some("in_bracket") => IN_SET,
        Some("cooldown") => COOLDOWN,
        Some("code_in_use") => CODE_IN_USE,
        _ => ERROR,
    }
}

/// A [`Refusal`] from the client as the strip's label.
pub fn label(r: &Refusal) -> &'static str {
    match r {
        Refusal::SignedOut => crate::strings::SIGNED_OUT,
        Refusal::Offline(_) => crate::strings::OFFLINE,
        Refusal::Status(_, code) => refusal_label(code.as_deref()),
        Refusal::BadAnswer => crate::strings::ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_by_default_production_one_switch() {
        assert_eq!(DEFAULT_SITE, Site::Staging);
        assert_eq!(Site::configured(None).base(), Base { secure: true, host: "bracket.gsd.sh".into(), port: 443 });
        assert_eq!(Site::configured(Some("production")).base(), Base::real());
        assert_eq!(Site::configured(Some(" Staging ")), Site::Staging);
        assert_eq!(Site::configured(Some("nonsense")), DEFAULT_SITE);
    }

    #[test]
    fn the_native_app_defaults() {
        // (the environment wins over these; the test runner has none of the MELEE_LADDER_* names set)
        if std::env::var_os("MELEE_LADDER_ISSUER").is_none() && std::env::var_os("MELEE_LADDER_CLIENT_ID").is_none() {
            let o = oidc().unwrap();
            assert_eq!((o.issuer.origin().as_str(), o.client_id.as_str(), o.project_id.as_deref()), (ISSUER, CLIENT_ID, Some(PROJECT_ID)));
        }
    }

    #[test]
    fn only_loopback() {
        assert_eq!(loopback_port("127.0.0.1:8080"), Some(8080));
        assert_eq!(loopback_port("http://127.0.0.1:8080/"), Some(8080));
        assert_eq!(loopback_port("8080"), Some(8080));
        assert_eq!(loopback_port("10.0.0.1:80"), None);
        assert_eq!(loopback_port("localhost:80"), None);
        assert_eq!(loopback_port("https://melee.rs"), None);
        let c = Config::loopback("127.0.0.1:9", "x.json".into()).unwrap();
        assert_eq!((c.base.secure, c.base.host.as_str(), c.base.port), (false, "127.0.0.1", 9));
    }

    #[test]
    fn refusals_are_labels() {
        assert_eq!(label(&Refusal::SignedOut), crate::strings::SIGNED_OUT);
        assert_eq!(label(&Refusal::Offline("x".into())), crate::strings::OFFLINE);
        assert_eq!(label(&Refusal::Status(403, Some("not_member".into()))), crate::strings::MEMBERS_ONLY);
        assert_eq!(label(&Refusal::Status(500, None)), crate::strings::ERROR);
    }
}
