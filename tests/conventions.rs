// Rules that were prose in CLAUDE.md and src/pill/CLAUDE.md, checked against
// the source instead. A failure names the rule; the reason lives at the code
// the rule protects.

use std::fs;
use std::path::{Path, PathBuf};

fn src() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Every `.rs` file under `dir`, with its code lines (comments dropped).
fn code(dir: &Path) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(code(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            let rel = path
                .strip_prefix(src())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let lines = fs::read_to_string(&path)
                .unwrap()
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .map(str::to_owned)
                .collect();
            out.push((rel, lines));
        }
    }
    out
}

/// `file:line` for every code line under src/ that matches `hit`.
fn find(hit: impl Fn(&str) -> bool) -> Vec<String> {
    code(&src())
        .into_iter()
        .flat_map(|(file, lines)| {
            lines
                .into_iter()
                .filter(|l| hit(l))
                .map(move |l| format!("{file}: {}", l.trim()))
        })
        .collect()
}

#[test]
fn only_the_proximity_ladder_arms_a_timer() {
    // pill::host turns pill::ladder's answer into the loop's ControlFlow.
    let hits = find(|l| l.contains("WaitUntil") || l.contains("ControlFlow::Poll"));
    assert!(
        hits.iter().all(|h| h.starts_with("pill/host.rs:")),
        "only pill::ladder (via pill/host.rs) may arm a timer; wake the loop instead: {hits:#?}"
    );
}

#[test]
fn every_ex_style_write_goes_through_write_ex_style() {
    let hits = find(|l| l.contains("SetWindowLongPtrW(") && l.contains("GWL_EXSTYLE"));
    assert_eq!(
        hits.len(),
        1,
        "write GWL_EXSTYLE only via pill::window::write_ex_style: {hits:#?}"
    );
    let frame_changed = find(|l| l.contains("SWP_FRAMECHANGED"));
    assert!(
        frame_changed.is_empty(),
        "SWP_FRAMECHANGED breaks the pill's click-through: {frame_changed:#?}"
    );
}

#[test]
fn the_pill_draws_only_through_canvas() {
    // Canvas records the damage; a draw straight on the Pixmap is never cleared.
    let hits = find(|l| l.contains("pm.pm."));
    assert!(
        hits.is_empty(),
        "draw through Canvas, not its Pixmap: {hits:#?}"
    );
}

#[test]
fn settings_colours_and_text_sizes_come_from_the_theme() {
    let hits: Vec<_> = find(|l| {
        ["rgb(", "rgba(", "hsla(", "text_size(px("]
            .iter()
            .any(|p| l.contains(p))
    })
    .into_iter()
    .filter(|h| h.starts_with("settings_ui/") && !h.starts_with("settings_ui/theme.rs:"))
    .collect();
    assert!(
        hits.is_empty(),
        "use a theme.rs role or TEXT_* size, not a literal: {hits:#?}"
    );
}

#[test]
fn comments_wrap_at_rustfmts_width() {
    // rustfmt wraps code at 100 columns but leaves comments alone.
    fn scan(dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                for (n, l) in fs::read_to_string(&path).unwrap().lines().enumerate() {
                    if l.trim_start().starts_with("//") && l.chars().count() > 100 {
                        out.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    let mut long = Vec::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    scan(&root.join("src"), &mut long);
    scan(&root.join("tests"), &mut long);
    assert!(
        long.is_empty(),
        "rewrap these comments to 100 columns: {long:#?}"
    );
}
