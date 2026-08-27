//! Shared plumbing for the three `org.freedesktop.impl.portal.*` interfaces:
//! the `Request` object, and typed accessors for the `a{sv}` options vardict.

use std::collections::HashMap;

use zbus::interface;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::Connection;

use xdpv::proc::Cancellable;

/// Every impl.portal method returns `(response_code, results)`.
pub type Response = (u32, HashMap<String, OwnedValue>);

pub fn bare(code: u32) -> Response {
    (code, HashMap::new())
}

/// The per-call `org.freedesktop.impl.portal.Request` object.
///
/// Exported at the caller-supplied handle for the duration of the call so that
/// `Close()` can actually abort the work -- the C reference backends export a
/// `Close` that only tears down the object and leaves the child process running.
pub struct Request {
    cancel: Cancellable,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self) {
        log_debug!("request: closed by caller");
        self.cancel.cancel();
    }
}

/// Export the Request object and hand back its cancellation handle.
pub async fn begin(conn: &Connection, handle: &ObjectPath<'_>) -> Cancellable {
    let cancel = Cancellable::new();
    let obj = Request { cancel: cancel.clone() };
    if let Err(e) = conn.object_server().at(handle, obj).await {
        // Not fatal: we simply lose the ability to cancel this one call.
        log_warn!("request: cannot export {handle}: {e}");
    }
    cancel
}

/// Tear the Request object down once the call has produced its answer.
pub async fn end(conn: &Connection, handle: &ObjectPath<'_>) {
    if let Err(e) = conn.object_server().remove::<Request, _>(handle).await {
        log_debug!("request: cannot remove {handle}: {e}");
    }
}

/// The `a{sv}` options vardict, borrowed from the incoming message rather than
/// deep-cloned into `OwnedValue`.
pub type Options<'a> = HashMap<String, Value<'a>>;

/// Strip any variant wrapping.
///
/// Whether a `v` arrives already unwrapped or as a `Value::Value` depends on
/// the sending D-Bus implementation -- GDBus and sd-bus differ here. Every
/// accessor normalises first so both are handled.
fn unwrap_variant<'v>(value: &'v Value<'v>) -> &'v Value<'v> {
    match value {
        Value::Value(inner) => unwrap_variant(inner),
        other => other,
    }
}

fn get<'v>(options: &'v Options<'v>, key: &str) -> Option<&'v Value<'v>> {
    options.get(key).map(unwrap_variant)
}

pub fn opt_bool(options: &Options<'_>, key: &str) -> Option<bool> {
    match get(options, key)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn opt_u32(options: &Options<'_>, key: &str) -> Option<u32> {
    match get(options, key)? {
        Value::U32(n) => Some(*n),
        Value::I32(n) => u32::try_from(*n).ok(),
        _ => None,
    }
}

pub fn opt_string(options: &Options<'_>, key: &str) -> Option<String> {
    match get(options, key)? {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

/// Read an `ay` value by walking the array explicitly.
fn value_to_bytes(value: &Value<'_>) -> Option<Vec<u8>> {
    let Value::Array(array) = unwrap_variant(value) else { return None };
    let mut out = Vec::with_capacity(array.len());
    for item in array.iter() {
        match unwrap_variant(item) {
            Value::U8(b) => out.push(*b),
            _ => return None,
        }
    }
    Some(out)
}

/// Read an `ay` option, as used for `current_folder` and `current_file`.
pub fn opt_bytes(options: &Options<'_>, key: &str) -> Option<Vec<u8>> {
    value_to_bytes(get(options, key)?)
}

/// Read an `aay` option, as used for `files` in SaveFiles.
pub fn opt_byte_arrays(options: &Options<'_>, key: &str) -> Option<Vec<Vec<u8>>> {
    let Value::Array(outer) = get(options, key)? else { return None };
    outer.iter().map(value_to_bytes).collect()
}

/// Wrap a value for the results vardict, logging rather than propagating the
/// (practically impossible) conversion failure.
pub fn result_value<'a, T: Into<Value<'a>>>(v: T) -> Option<OwnedValue> {
    match OwnedValue::try_from(v.into()) {
        Ok(v) => Some(v),
        Err(e) => {
            log_error!("portal: cannot build result value: {e}");
            None
        }
    }
}

/// Build a results vardict from `(key, value)` pairs.
pub fn results<'a, I, T>(pairs: I) -> HashMap<String, OwnedValue>
where
    I: IntoIterator<Item = (&'static str, T)>,
    T: Into<Value<'a>>,
{
    let mut map = HashMap::new();
    for (k, v) in pairs {
        if let Some(v) = result_value(v) {
            map.insert(k.to_owned(), v);
        }
    }
    map
}
