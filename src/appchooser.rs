//! `org.freedesktop.impl.portal.AppChooser`, version 2.
//!
//! There is no `org.freedesktop.impl.portal.OpenURI` interface to implement --
//! xdg-desktop-portal serves `org.freedesktop.portal.OpenURI` itself through
//! GIO and only delegates here when it has no default handler for the URI, or
//! when the caller explicitly asked to be prompted. This backend is what makes
//! link opening work on a system with no registered handlers at all.
//!
//! Rather than showing a picker, we answer immediately with `xdpv-open`, whose
//! `.desktop` entry claims the scheme handlers and whose `Exec=` runs the
//! command named in the `[openuri]` config section.

use std::sync::Arc;

use zbus::interface;
use zbus::zvariant::ObjectPath;
use zbus::Connection;

use xdpv::config::Config;
use xdpv::{RESPONSE_ERROR, RESPONSE_SUCCESS};

use crate::portal::{self, Options, Response};

/// App id of the shipped handler, i.e. `xdpv-open.desktop` minus the suffix.
pub const HANDLER: &str = "xdpv-open";

pub struct AppChooser {
    cfg: Arc<Config>,
}

impl AppChooser {
    pub fn new(cfg: Arc<Config>) -> Self {
        Self { cfg }
    }

    /// Is there a rule naming this URI or content type specifically?
    fn has_exact_rule(&self, options: &Options<'_>) -> bool {
        if let Some(uri) = portal::opt_string(options, "uri") {
            if self.cfg.openuri_exact(&uri).is_some() {
                return true;
            }
        }
        if let Some(ct) = portal::opt_string(options, "content_type") {
            if self.cfg.openuri_rule_for_type(&ct).is_some() {
                return true;
            }
        }
        false
    }

    /// Decide what to launch.
    ///
    /// A rule naming this scheme or type wins outright. Otherwise we defer to
    /// whatever xdg-desktop-portal actually found -- a real application that
    /// claims the type is a better answer than our catch-all. The `default`
    /// rule is exactly that: a last resort.
    fn decide(&self, choices: &[String], options: &Options<'_>) -> Option<String> {
        if self.has_exact_rule(options) {
            return Some(HANDLER.to_owned());
        }

        if let Some(last) = portal::opt_string(options, "last_choice") {
            if choices.iter().any(|c| *c == last) {
                log_debug!("appchooser: reusing last choice '{last}'");
                return Some(last);
            }
        }
        if let Some(first) = choices.first() {
            log_debug!("appchooser: falling back to offered candidate '{first}'");
            return Some(first.clone());
        }

        if self.cfg.openuri_default().is_some() {
            log_debug!("appchooser: falling back to the [openuri] default rule");
            return Some(HANDLER.to_owned());
        }
        None
    }
}

#[interface(name = "org.freedesktop.impl.portal.AppChooser")]
impl AppChooser {
    async fn choose_application(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        choices: Vec<String>,
        options: Options<'_>,
    ) -> Response {
        log_debug!(
            "appchooser: request from '{app_id}' uri={:?} type={:?} choices={choices:?}",
            portal::opt_string(&options, "uri"),
            portal::opt_string(&options, "content_type"),
        );

        // Exported purely so a Close() during the call is not an error; we
        // answer synchronously, so there is nothing to cancel.
        let _cancel = portal::begin(conn, &handle).await;
        let decision = self.decide(&choices, &options);
        portal::end(conn, &handle).await;

        let Some(choice) = decision else {
            log_error!(
                "appchooser: nothing can open this and no [openuri] rule matched \
                 -- add one to {}",
                xdpv::config::search_paths()[0].display()
            );
            return portal::bare(RESPONSE_ERROR);
        };

        log_info!("appchooser: chose '{choice}'");
        let mut results = portal::results([("choice", choice)]);

        // Pass the activation token straight back: no user interaction happened
        // here, so the caller's token is still the right one to launch with.
        if let Some(token) = portal::opt_string(&options, "activation_token") {
            if let Some(v) = portal::result_value(token) {
                results.insert("activation_token".to_owned(), v);
            }
        }

        (RESPONSE_SUCCESS, results)
    }

    /// The frontend may refine the candidate list while a chooser dialog is up.
    /// We never have one up, so there is nothing to refine.
    async fn update_choices(&self, _handle: ObjectPath<'_>, _choices: Vec<String>) {}

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
