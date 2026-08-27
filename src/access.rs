//! `org.freedesktop.impl.portal.Access` -- the deny/grant question.
//!
//! Not optional, despite serving no interface we were asked for:
//! xdg-desktop-portal refuses to expose `org.freedesktop.portal.Screenshot` at
//! all unless *some* backend provides Access ("the screenshot portal requires
//! an access impl"). Without this module the Screenshot portal does not exist,
//! no matter how good the Screenshot backend is.
//!
//! The policy is configurable because auto-granting is a security decision.
//! It defaults to `allow`, which matches the single-user desktop this is built
//! for and is what makes screenshots work out of the box; `deny` and an
//! external `prompt` command are both available.

use std::ffi::OsStr;
use std::sync::Arc;

use zbus::interface;
use zbus::zvariant::ObjectPath;
use zbus::Connection;

use xdpv::config::{self, AccessPolicy, Config};
use xdpv::proc::{self, Cancellable};
use xdpv::{RESPONSE_CANCELLED, RESPONSE_SUCCESS};

use crate::portal::{self, Options, Response};

pub struct Access {
    cfg: Arc<Config>,
}

impl Access {
    pub fn new(cfg: Arc<Config>) -> Self {
        Self { cfg }
    }

    async fn ask(&self, app_id: &str, title: &str, subtitle: &str, cancel: &Cancellable) -> u32 {
        match &self.cfg.access.policy {
            AccessPolicy::Allow => {
                log_info!("access: granting '{title}' for '{app_id}' (policy=allow)");
                RESPONSE_SUCCESS
            }
            AccessPolicy::Deny => {
                log_info!("access: denying '{title}' for '{app_id}' (policy=deny)");
                RESPONSE_CANCELLED
            }
            AccessPolicy::Prompt(template) => {
                let argv = config::subst(
                    template,
                    &[
                        ("title", OsStr::new(title)),
                        ("subtitle", OsStr::new(subtitle)),
                        ("app_id", OsStr::new(app_id)),
                    ],
                );
                // Exit status is the answer: zero grants, anything else denies.
                match proc::status(&argv, cancel).await {
                    Ok(s) if s.success() => RESPONSE_SUCCESS,
                    Ok(_) => RESPONSE_CANCELLED,
                    Err(e) => {
                        log_error!("access: prompt command failed: {e} -- denying");
                        RESPONSE_CANCELLED
                    }
                }
            }
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.Access")]
impl Access {
    #[allow(clippy::too_many_arguments)]
    async fn access_dialog(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        _options: Options<'_>,
    ) -> Response {
        log_debug!("access: '{title}' / '{subtitle}' / '{body}' for '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.ask(app_id, title, subtitle, &cancel).await;
        portal::end(conn, &handle).await;
        portal::bare(response)
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}
