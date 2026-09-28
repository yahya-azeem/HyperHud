// Hybrid screen reader. AT-SPI2 first (via the embedded a11y.py helper), with a
// vision fallback for apps that expose no accessibility tree.

use crate::systemone::Candidate;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
struct RawNode {
    role: String,
    name: String,
    value: Option<String>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    #[serde(default)]
    actions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Target {
    pub candidate: Candidate,
    pub role: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub value: Option<String>,
}

impl Target {
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
}

fn is_text_role(role: &str) -> bool {
    matches!(role, "entry" | "text" | "combo box" | "password text" | "spin button")
}

fn actionable(n: &RawNode) -> bool {
    !n.actions.is_empty() || is_text_role(&n.role) || matches!(n.role.as_str(), "link" | "menu item" | "check box" | "radio button" | "list item" | "table cell")
}

fn write_helper() -> Option<std::path::PathBuf> {
    let dir = crate::config::cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("a11y.py");
    let content = include_str!("a11y.py");
    let stale = std::fs::read_to_string(&path).map(|c| c != content).unwrap_or(true);
    if stale {
        std::fs::write(&path, content).ok()?;
    }
    Some(path)
}

/// Read the target app's accessibility tree. Empty when AT-SPI has nothing.
pub fn read(app: &str) -> Vec<Target> {
    let Some(path) = write_helper() else {
        return Vec::new();
    };
    let out = match std::process::Command::new("python3").arg(&path).arg(app).output() {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    if !out.status.success() {
        return Vec::new();
    }
    let nodes: Vec<RawNode> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut targets = Vec::new();
    for n in nodes {
        if !actionable(&n) || n.name.is_empty() {
            continue;
        }
        let key = format!("{}|{}|{}|{}", n.name, n.role, n.x, n.y);
        if !seen.insert(key) {
            continue;
        }
        let index = targets.len() + 1;
        let value = n.value.clone().filter(|v| !v.is_empty());
        let detail = format!(
            "[{index}] {} '{}'{}",
            n.role,
            n.name,
            value.as_ref().map(|v| format!(" value: '{v}'")).unwrap_or_default()
        );
        targets.push(Target {
            candidate: Candidate {
                id: format!("a11y_{index}"),
                label: n.name.clone(),
                detail,
            },
            role: n.role,
            x: n.x,
            y: n.y,
            w: n.w,
            h: n.h,
            value,
        });
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_text_and_buttons_actionable() {
        let entry = RawNode { role: "entry".into(), name: "Search".into(), value: None, x: 0, y: 0, w: 10, h: 10, actions: vec![] };
        let label = RawNode { role: "label".into(), name: "Hello".into(), value: None, x: 0, y: 0, w: 10, h: 10, actions: vec![] };
        assert!(actionable(&entry));
        assert!(!actionable(&label));
    }
}
