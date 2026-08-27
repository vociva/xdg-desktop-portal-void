//! Window geometry via `swaymsg -t get_tree`.
//!
//! This is what lets us honour the Window and ActiveWindow screenshot targets
//! of Screenshot interface v3. The wlr backend is stuck on v1 and can only ever
//! do whole-screen or a freehand drag.

use serde_json::Value;

use crate::config::osv;
use crate::proc::{self, Cancellable};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The `x,y WxH` form understood by both `grim -g` and `slurp -r`.
    pub fn geometry(&self) -> String {
        format!("{},{} {}x{}", self.x, self.y, self.w, self.h)
    }
}

/// Can we talk to sway at all? Checked once at startup to decide which
/// screenshot targets to advertise.
pub fn available() -> bool {
    proc::have("swaymsg") && std::env::var_os("SWAYSOCK").is_some()
}

async fn get_tree(cancel: &Cancellable) -> Option<Value> {
    let argv = osv(["swaymsg", "-t", "get_tree", "-r"]);
    let raw = proc::output_string(&argv, cancel).await?;
    match serde_json::from_str(&raw) {
        Ok(v) => Some(v),
        Err(e) => {
            log_error!("sway: cannot parse get_tree output: {e}");
            None
        }
    }
}

fn rect_of(node: &Value) -> Option<Rect> {
    let r = node.get("rect")?;
    let get = |k: &str| r.get(k)?.as_i64();
    let (x, y, w, h) = (get("x")?, get("y")?, get("width")?, get("height")?);
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(Rect { x: x as i32, y: y as i32, w: w as i32, h: h as i32 })
}

/// A tree node is a real window if sway attached a pid to it.
fn is_window(node: &Value) -> bool {
    node.get("pid").and_then(Value::as_i64).is_some()
}

fn visible(node: &Value) -> bool {
    node.get("visible").and_then(Value::as_bool).unwrap_or(false)
}

fn walk(node: &Value, out: &mut Vec<(Rect, bool)>) {
    if is_window(node) && visible(node) {
        if let Some(r) = rect_of(node) {
            let focused = node.get("focused").and_then(Value::as_bool).unwrap_or(false);
            out.push((r, focused));
        }
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(Value::as_array) {
            for child in children {
                walk(child, out);
            }
        }
    }
}

async fn collect(cancel: &Cancellable) -> Vec<(Rect, bool)> {
    let Some(tree) = get_tree(cancel).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(&tree, &mut out);
    out
}

/// Geometry of every visible window, for feeding to `slurp -r`.
pub async fn windows(cancel: &Cancellable) -> Vec<Rect> {
    collect(cancel).await.into_iter().map(|(r, _)| r).collect()
}

/// Geometry of the focused window.
pub async fn focused_window(cancel: &Cancellable) -> Option<Rect> {
    collect(cancel).await.into_iter().find(|(_, f)| *f).map(|(r, _)| r)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A cut-down get_tree reply: one visible focused window, one on a hidden
    // workspace, and a container with no pid that must not be picked up.
    const TREE: &str = r#"{
      "id": 1, "type": "root", "rect": {"x":0,"y":0,"width":3440,"height":1440},
      "nodes": [
        { "id": 3, "type": "output", "rect": {"x":0,"y":0,"width":3440,"height":1440},
          "nodes": [
            { "id": 5, "type": "workspace", "visible": true,
              "rect": {"x":0,"y":0,"width":3440,"height":1440},
              "nodes": [
                { "id": 7, "type": "con", "pid": 900, "focused": true, "visible": true,
                  "rect": {"x":10,"y":20,"width":800,"height":600} },
                { "id": 8, "type": "con", "pid": 901, "focused": false, "visible": true,
                  "rect": {"x":820,"y":20,"width":700,"height":600} }
              ],
              "floating_nodes": [
                { "id": 9, "type": "floating_con", "pid": 902, "focused": false, "visible": true,
                  "rect": {"x":100,"y":100,"width":400,"height":300} }
              ]
            },
            { "id": 6, "type": "workspace", "visible": false,
              "rect": {"x":0,"y":0,"width":3440,"height":1440},
              "nodes": [
                { "id": 10, "type": "con", "pid": 903, "focused": false, "visible": false,
                  "rect": {"x":0,"y":0,"width":100,"height":100} }
              ]
            }
          ]
        }
      ]
    }"#;

    fn parsed() -> Vec<(Rect, bool)> {
        let v: Value = serde_json::from_str(TREE).unwrap();
        let mut out = Vec::new();
        walk(&v, &mut out);
        out
    }

    #[test]
    fn finds_only_visible_windows() {
        let found = parsed();
        assert_eq!(found.len(), 3, "hidden workspace and bare containers excluded");
    }

    #[test]
    fn finds_the_focused_window() {
        let focused = parsed().into_iter().find(|(_, f)| *f).unwrap().0;
        assert_eq!(focused, Rect { x: 10, y: 20, w: 800, h: 600 });
        assert_eq!(focused.geometry(), "10,20 800x600");
    }

    #[test]
    fn includes_floating_windows() {
        assert!(parsed().iter().any(|(r, _)| r.w == 400 && r.h == 300));
    }
}
