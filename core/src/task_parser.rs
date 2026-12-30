use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Parsed Android task/window metadata for one package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub task_id: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub has_bounds: bool,
    pub visible: bool,
    pub saw_true_visible: bool,
    pub saw_false_visible: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub raw_block: String,
}

impl Default for TaskInfo {
    fn default() -> Self {
        Self {
            task_id: String::new(),
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            has_bounds: false,
            visible: true,
            saw_true_visible: false,
            saw_false_visible: false,
            raw_block: String::new(),
        }
    }
}

impl TaskInfo {
    pub fn area(&self) -> i64 {
        if !self.has_bounds {
            return i64::MAX;
        }
        let w = (self.right as i64 - self.left as i64).max(0);
        let h = (self.bottom as i64 - self.top as i64).max(0);
        w.saturating_mul(h)
    }

    pub fn apply_visibility(&mut self, line: &str) {
        if line.contains("visible=true") || line.contains("mVisible=true") {
            self.saw_true_visible = true;
            self.visible = true;
        }
        if line.contains("visible=false") || line.contains("mVisible=false") {
            self.saw_false_visible = true;
            if !self.saw_true_visible {
                self.visible = false;
            }
        }
    }

    /// Selects the smallest valid child bounds (w >= 100 && h >= 100) so parent
    /// display/root task bounds never shadow the freeform/split window bounds.
    pub fn apply_bounds_if_better(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
        if right <= left || bottom <= top {
            return;
        }
        let w = right as i64 - left as i64;
        let h = bottom as i64 - top as i64;
        if w < 100 || h < 100 {
            return;
        }
        let cand_area = w.saturating_mul(h);
        if !self.has_bounds || cand_area < self.area() {
            self.left = left;
            self.top = top;
            self.right = right;
            self.bottom = bottom;
            self.has_bounds = true;
        }
    }
}

struct TaskPatterns {
    bounds: Option<Regex>,
    rect_bounds: Option<Regex>,
    task_id_eq: Option<Regex>,
    task_id_hash: Option<Regex>,
    focus_pkg: Option<Regex>,
    focus_app_pkg: Option<Regex>,
}

fn task_patterns() -> &'static TaskPatterns {
    static PATS: OnceLock<TaskPatterns> = OnceLock::new();
    PATS.get_or_init(|| TaskPatterns {
        bounds: Regex::new(r"bounds=\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]").ok(),
        rect_bounds: Regex::new(r"Rect\((-?\d+),\s*(-?\d+)\s*-\s*(-?\d+),\s*(-?\d+)\)").ok(),
        task_id_eq: Regex::new(r"taskId=(\d+)").ok(),
        task_id_hash: Regex::new(r"#(\d+)\b").ok(),
        focus_pkg: Regex::new(r"mCurrentFocus=Window\{[^}]*\s([A-Za-z0-9_.]+)/").ok(),
        focus_app_pkg: Regex::new(r"mFocusedApp=[^}]*\s([A-Za-z0-9_.]+)/").ok(),
    })
}

fn extract_task_id(line: &str) -> Option<String> {
    let pats = task_patterns();
    if let Some(ref re) = pats.task_id_eq {
        if let Some(c) = re.captures(line) {
            if let Some(m) = c.get(1) {
                return Some(m.as_str().to_string());
            }
        }
    }
    if let Some(ref re) = pats.task_id_hash {
        if let Some(c) = re.captures(line) {
            if let Some(m) = c.get(1) {
                return Some(m.as_str().to_string());
            }
        }
    }
    None
}

fn extract_bounds(line: &str) -> Option<(i32, i32, i32, i32)> {
    let pats = task_patterns();
    let parse_4 = |caps: &regex::Captures<'_>| -> Option<(i32, i32, i32, i32)> {
        let l = caps.get(1)?.as_str().parse::<i32>().ok()?;
        let t = caps.get(2)?.as_str().parse::<i32>().ok()?;
        let r = caps.get(3)?.as_str().parse::<i32>().ok()?;
        let b = caps.get(4)?.as_str().parse::<i32>().ok()?;
        if r > l && b > t {
            Some((l, t, r, b))
        } else {
            None
        }
    };
    if let Some(ref re) = pats.bounds {
        if let Some(caps) = re.captures(line) {
            if let Some(b) = parse_4(&caps) {
                return Some(b);
            }
        }
    }
    if let Some(ref re) = pats.rect_bounds {
        if let Some(caps) = re.captures(line) {
            if let Some(b) = parse_4(&caps) {
                return Some(b);
            }
        }
    }
    None
}

pub fn parse_task_line(line: &str) -> Option<TaskInfo> {
    if line.is_empty() {
        return None;
    }
    let mut info = TaskInfo::default();
    if let Some(tid) = extract_task_id(line) {
        info.task_id = tid;
    }
    if let Some((l, t, r, b)) = extract_bounds(line) {
        info.left = l;
        info.top = t;
        info.right = r;
        info.bottom = b;
        info.has_bounds = true;
    }
    info.apply_visibility(line);
    Some(info)
}

fn matches_pkg_in_line(line: &str, pkg: &str) -> bool {
    let slash = format!("{pkg}/");
    let colon_space = format!(":{pkg} ");
    let colon_brace = format!(":{pkg}}}");
    let eq_space = format!("={pkg} ");
    let eq_brace = format!("={pkg}}}");
    line.contains(&slash)
        || line.contains(&colon_space)
        || line.contains(&colon_brace)
        || line.contains(&eq_space)
        || line.contains(&eq_brace)
}

/// Parses `am stack list` and `dumpsys activity activities` into per-package `TaskInfo`.
pub fn parse_all_tasks(
    pkgs: &[String],
    stack_out: &str,
    dump_out: &str,
) -> HashMap<String, TaskInfo> {
    let mut out: HashMap<String, TaskInfo> = HashMap::new();

    if !stack_out.is_empty() && !stack_out.contains("Unknown command") {
        for line in stack_out.lines() {
            if !line.contains("taskId=") {
                continue;
            }
            for pkg in pkgs {
                if out.contains_key(pkg) {
                    continue;
                }
                let slash = format!("{pkg}/");
                if line.contains(&slash) {
                    if let Some(mut ti) = parse_task_line(line) {
                        if ti.has_bounds || !ti.task_id.is_empty() {
                            ti.raw_block = line.to_string();
                            out.insert(pkg.clone(), ti);
                        }
                    }
                }
            }
        }
    }

    let all_have_bounds = pkgs.iter().all(|p| out.get(p).is_some_and(|t| t.has_bounds));
    if all_have_bounds || dump_out.is_empty() {
        return out;
    }

    let merge_entry = |out: &mut HashMap<String, TaskInfo>, pkg: String, ti: TaskInfo| {
        if let Some(existing) = out.get_mut(&pkg) {
            if existing.task_id.is_empty() && !ti.task_id.is_empty() {
                existing.task_id = ti.task_id;
            }
            if !existing.has_bounds && ti.has_bounds {
                existing.apply_bounds_if_better(ti.left, ti.top, ti.right, ti.bottom);
            }
            if ti.saw_true_visible {
                existing.saw_true_visible = true;
                existing.visible = true;
            }
        } else {
            out.insert(pkg, ti);
        }
    };

    let mut current: Option<TaskInfo> = None;
    let mut matched_pkg: Option<String> = None;

    for line in dump_out.lines() {
        if line.contains("Task{") {
            if let (Some(ti), Some(pkg)) = (current.take(), matched_pkg.take()) {
                merge_entry(&mut out, pkg, ti);
            }
            let mut ti = TaskInfo {
                raw_block: line.trim().to_string(),
                ..TaskInfo::default()
            };
            if let Some(tid) = extract_task_id(line) {
                ti.task_id = tid;
            }
            ti.apply_visibility(line);
            if let Some((l, t, r, b)) = extract_bounds(line) {
                ti.apply_bounds_if_better(l, t, r, b);
            }
            let mut found_pkg = None;
            for pkg in pkgs {
                if matches_pkg_in_line(line, pkg) {
                    found_pkg = Some(pkg.clone());
                    break;
                }
            }
            current = Some(ti);
            matched_pkg = found_pkg;
        } else if let Some(ref mut ti) = current {
            if ti.raw_block.len() < 1_024 {
                ti.raw_block.push('\n');
                ti.raw_block.push_str(line.trim());
            }
            if ti.task_id.is_empty() {
                if let Some(tid) = extract_task_id(line) {
                    ti.task_id = tid;
                }
            }
            if matched_pkg.is_none() {
                for pkg in pkgs {
                    if matches_pkg_in_line(line, pkg) {
                        matched_pkg = Some(pkg.clone());
                        break;
                    }
                }
            }
            if let Some((l, t, r, b)) = extract_bounds(line) {
                ti.apply_bounds_if_better(l, t, r, b);
            }
            ti.apply_visibility(line);
        }
    }

    if let (Some(ti), Some(pkg)) = (current, matched_pkg) {
        merge_entry(&mut out, pkg, ti);
    }

    out
}

/// Extracts the currently focused package name from `dumpsys window`.
pub fn parse_focused(win_out: &str) -> String {
    if win_out.is_empty() {
        return String::new();
    }
    let pats = task_patterns();
    if let Some(ref re) = pats.focus_pkg {
        for caps in re.captures_iter(win_out) {
            if let Some(m) = caps.get(1) {
                let p = m.as_str();
                if !p.is_empty() && p != "null" {
                    return p.to_string();
                }
            }
        }
    }
    if let Some(ref re) = pats.focus_app_pkg {
        for caps in re.captures_iter(win_out) {
            if let Some(m) = caps.get(1) {
                let p = m.as_str();
                if !p.is_empty() && p != "null" {
                    return p.to_string();
                }
            }
        }
    }
    String::new()
}

/// Returns true if `pkg`'s task is hidden or overlapped by another visible task.
pub fn is_covered(pkg: &str, ti: &TaskInfo, all_tasks: &HashMap<String, TaskInfo>) -> bool {
    if !ti.visible {
        return true;
    }
    for (other_pkg, oi) in all_tasks {
        if other_pkg == pkg {
            continue;
        }
        if oi.visible
            && oi.has_bounds
            && oi.left < ti.right
            && ti.left < oi.right
            && oi.top < ti.bottom
            && ti.top < oi.bottom
        {
            return true;
        }
    }
    false
}
