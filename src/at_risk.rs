//! What a deploy would lose from a file it writes over.
//!
//! Every place that writes a rendered template over a file on disk asks here first:
//! the commit gate shows it and stops, `nit update` leaves the file alone, `nit apply`
//! and `nit bootstrap` replace it. All of them keep a copy for `nit pick`. Until
//! 2026-12-12 only the commit asked about a file nit never wrote; the nightly, `nit
//! apply` and bootstrap replaced such a file with nothing kept. And every path read a
//! file that is not text as "nothing there", so it was replaced unseen: `defaults
//! write` turns a plist into Apple's binary form.

use crate::settings::{self, Settings};
use crate::syncbase;
use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::Path;

/// Whether a template target carries a genuine local edit to reconcile.
///
/// Drift matters only when the target differs from BOTH the recorded sync-base
/// AND the freshly-rendered source. If `render == target` the source has caught
/// up to the local edit (e.g. the edit was incorporated into the template, or a
/// prior source-wins deploy already wrote it), so writing the render is a no-op
/// — there is nothing to preserve or clobber. Requiring `target != render` (not
/// just the historical `base != target`) is what lets a resolved drift self-heal
/// instead of phantom-reporting forever and skipping the file every nightly run.
pub(crate) fn is_real_drift(base: Option<&str>, target: Option<&str>, render: &str) -> bool {
    matches!((base, target), (Some(b), Some(t)) if b != t && t != render)
}

/// A target as it is on disk: `None` when nothing is there. A file that exists but
/// cannot be read is an error, never "nothing there", so it is not replaced unseen.
pub(crate) fn read_target(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A file a deploy would change, holding something nobody committed: an edit made
/// since nit last wrote it, or a file nit never wrote that differs from the render.
/// A missing file, one equal to what nit last wrote, and one equal to the render
/// hold nothing to lose.
pub(crate) struct AtRisk {
    rel: String,
    /// What nit last wrote there; `None` when nit never wrote the file.
    base: Option<String>,
    target: Vec<u8>,
    render: String,
}

impl AtRisk {
    /// `target` is the file's bytes, from `read_target`.
    pub(crate) fn find(
        rel: &str,
        base: Option<String>,
        target: Option<Vec<u8>>,
        render: String,
    ) -> Option<Self> {
        let target = target?;
        let text = std::str::from_utf8(&target).ok();
        let at_risk = match (&base, text) {
            (Some(b), Some(t)) => is_real_drift(Some(b.as_str()), Some(t), &render),
            (None, Some(t)) => t != render,
            // nit writes only text, so a file that is not text holds something else.
            (_, None) => true,
        };
        at_risk.then(|| AtRisk {
            rel: rel.to_string(),
            base,
            target,
            render,
        })
    }

    /// Whether nit never wrote this file (rather than someone editing it since).
    pub(crate) fn never_written(&self) -> bool {
        self.base.is_none()
    }

    /// The file as text, for showing; bytes that are not text show as \u{fffd}.
    fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.target)
    }

    fn is_text(&self) -> bool {
        std::str::from_utf8(&self.target).is_ok()
    }

    /// What the file is, before the diff.
    pub(crate) fn headline(&self) -> String {
        let note = if !self.is_text() {
            ", not plain text, so shown only in part"
        } else if self.same_settings() {
            ", with the same settings: only comments, order or layout differ"
        } else {
            ""
        };
        if self.never_written() {
            format!(
                "{} exists and nit never wrote it; the template would replace it (+ lines are in the file now{note}):",
                self.rel
            )
        } else {
            format!(
                "{} was edited since nit last wrote it; the template would replace these edits{note}:",
                self.rel
            )
        }
    }

    /// Whether the file holds the same settings as the template would write there, so that
    /// only comments, order and layout differ. A file nit cannot parse never counts.
    pub(crate) fn same_settings(&self) -> bool {
        match (
            self.settings(),
            settings::read(&self.rel, self.render.as_bytes()),
        ) {
            (Some(now), Some(then)) => now == then,
            _ => false,
        }
    }

    /// The one line a deploy prints when it replaced such a file without stopping.
    pub(crate) fn replaced_same_settings(&self) -> String {
        format!(
            "{0} held the same settings as the template, with other comments or layout: replaced, its old text is kept (`nit pick {0}`)",
            self.rel
        )
    }

    fn settings(&self) -> Option<Settings> {
        settings::read(&self.rel, &self.target)
    }

    /// What nobody committed and the deploy would undo, in one line: the settings with
    /// their value now and in the template, or, in a file without settings, the lines.
    /// It is the last thing the stop prints, since sessions cut output to its end.
    pub(crate) fn what_would_go(&self) -> String {
        let items = self
            .settings_that_would_go()
            .unwrap_or_else(|| self.lines_that_would_go());
        if items.is_empty() {
            return "only comments, order or layout edited by hand".to_string();
        }
        let shown: Vec<String> = items.iter().take(4).map(|i| shorten(i, 90)).collect();
        let more = items.len() - shown.len();
        let more = if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        };
        format!("{}{}", shown.join(", "), more)
    }

    /// `None` when the file or the render has no settings to compare. Of an edited file
    /// only the hand's own changes count: what the template changes is this commit's work.
    fn settings_that_would_go(&self) -> Option<Vec<String>> {
        let now = self.settings()?;
        let then = settings::read(&self.rel, self.render.as_bytes())?;
        let base = self
            .base
            .as_ref()
            .and_then(|b| settings::read(&self.rel, b.as_bytes()));
        let names: std::collections::BTreeSet<&String> = now.keys().chain(then.keys()).collect();
        let value = |v: Option<&String>| v.map_or("gone".to_string(), |v| shorten(v, 40));
        Some(
            names
                .into_iter()
                .filter(|k| now.get(*k) != then.get(*k))
                .filter(|k| base.as_ref().is_none_or(|b| now.get(*k) != b.get(*k)))
                .map(|k| format!("{k} {} \u{2192} {}", value(now.get(k)), value(then.get(k))))
                .collect(),
        )
    }

    /// The lines someone wrote that would go, then the ones they removed that would return.
    fn lines_that_would_go(&self) -> Vec<String> {
        let diff = self.diff();
        let lines = |sign: char| -> Vec<String> {
            diff.lines()
                .filter_map(|l| l.strip_prefix(sign))
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| format!("`{}`", shorten(l, 70)))
                .collect()
        };
        let go = lines('+').into_iter().map(|l| format!("{l} \u{2192} gone"));
        let back = lines('-').into_iter().map(|l| format!("gone \u{2192} {l}"));
        if self.never_written() {
            go.collect()
        } else {
            go.chain(back).collect()
        }
    }

    /// What the file holds that the deploy would change: the edit, or the whole
    /// file against the render.
    pub(crate) fn diff(&self) -> String {
        match &self.base {
            Some(base) => syncbase::diff_text(base, &self.text()),
            None => syncbase::diff_text(&self.render, &self.text()),
        }
    }

    /// Whether this session has seen exactly this version of the file.
    pub(crate) fn seen_by(&self, acks: &HashMap<String, syncbase::AckEntry>) -> bool {
        acks.get(&self.rel)
            .is_some_and(|a| a.target_hash == syncbase::hash_bytes(&self.target))
    }

    /// Record that this session has seen this version. Only a caller that has just
    /// printed `diff()` calls this: nothing else counts as a look. Nor does a diff whose
    /// reader had already gone (`nit commit … | head -3`).
    pub(crate) fn record_seen(&self) {
        if crate::output::was_cut() {
            return;
        }
        syncbase::write_ack(
            &self.rel,
            &syncbase::hash_bytes(&self.target),
            &syncbase::hash_content(&self.render),
        );
    }

    /// Keep what the file holds before a deploy replaces it (`nit pick` shows it): the
    /// edit, or the whole of a file nit never wrote, and the exact bytes when it is not
    /// text. On an error nothing is kept, and the caller must not replace the file.
    pub(crate) fn keep(&self) -> io::Result<()> {
        let diff = syncbase::diff_text(self.base.as_deref().unwrap_or(""), &self.text());
        let bytes = (!self.is_text()).then_some(self.target.as_slice());
        syncbase::keep_replaced(&self.rel, &diff, bytes)
    }

    /// Note that a deploy left the file alone, for `nit status` and `nit list`.
    pub(crate) fn note_skipped(&self) {
        syncbase::save_drift(&self.rel, &self.diff());
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{cut}\u{2026}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(base: Option<&str>, target: Option<&str>, render: &str) -> Option<AtRisk> {
        AtRisk::find(
            "f",
            base.map(String::from),
            target.map(|t| t.as_bytes().to_vec()),
            render.to_string(),
        )
    }

    #[test]
    fn nothing_is_at_risk_in_an_absent_untouched_or_already_rendered_file() {
        assert!(find(None, None, "r").is_none(), "absent, never written");
        assert!(find(Some("b"), None, "r").is_none(), "deleted since");
        assert!(find(Some("b"), Some("b"), "r").is_none(), "untouched");
        assert!(find(Some("b"), Some("r"), "r").is_none(), "edit caught up");
        assert!(find(None, Some("r"), "r").is_none(), "equals the render");
    }

    #[test]
    fn an_edit_is_shown_against_what_nit_last_wrote() {
        let r = find(Some("a\n"), Some("a\nedit\n"), "new\n").unwrap();
        assert!(!r.never_written());
        assert_eq!(r.diff(), " a\n+edit\n");
    }

    #[test]
    fn a_file_nit_never_wrote_is_shown_against_the_render() {
        let r = find(None, Some("mine\nboth\n"), "both\nnew\n").unwrap();
        assert!(r.never_written());
        assert_eq!(r.diff(), "+mine\n both\n-new\n");
    }

    fn toml(base: Option<&str>, target: &str, render: &str) -> AtRisk {
        AtRisk::find(
            "c.toml",
            base.map(String::from),
            Some(target.as_bytes().to_vec()),
            render.to_string(),
        )
        .unwrap()
    }

    #[test]
    fn same_settings_needs_both_sides_to_parse() {
        assert!(toml(None, "a=1 # x\n", "a = 1\n").same_settings());
        assert!(!toml(None, "a=2\n", "a = 1\n").same_settings());
        assert!(
            !toml(None, "a=\n", "a = 1\n").same_settings(),
            "broken by hand"
        );
        assert!(
            !toml(None, "a=1\n", "a = \n").same_settings(),
            "broken template"
        );
        assert!(!find(None, Some("a=1 \n"), "a=1\n").unwrap().same_settings());
    }

    #[test]
    fn what_would_go_is_what_the_hand_changed() {
        let r = toml(Some("a=1\nb=1\nc=1\n"), "a=1\nb=2\n", "a=9\nb=1\nc=1\n");
        assert_eq!(r.what_would_go(), "b 2 \u{2192} 1, c gone \u{2192} 1");
        let r = toml(Some("a=1\n"), "# x\na=1\n", "a=2\n");
        assert!(r.what_would_go().starts_with("only comments"));
        let r = find(Some("x\ny\n"), Some("x\nz\n"), "new\n").unwrap();
        assert_eq!(r.what_would_go(), "`z` \u{2192} gone, gone \u{2192} `y`");
    }

    #[test]
    fn what_would_go_stays_one_short_line() {
        let long: String = (0..30)
            .map(|i| format!("k{i} = \"{}\"\n", "v".repeat(200)))
            .collect();
        let line = toml(None, &long, "a = 1\n").what_would_go();
        assert!(line.contains("and 27 more"), "{line}");
        assert!(!line.contains('\n') && line.chars().count() < 400, "{line}");
    }

    #[test]
    fn a_file_that_is_not_text_is_at_risk_and_says_so() {
        let binary = b"bplist00\xd1\x01\x02\xff".to_vec();
        for base in [None, Some("a\n".to_string())] {
            let r = AtRisk::find("f", base, Some(binary.clone()), "render\n".into()).unwrap();
            assert!(r.headline().contains("not plain text"), "{}", r.headline());
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_not_an_absent_file() {
        let dir = tempfile::TempDir::new().unwrap();
        assert!(read_target(dir.path()).is_err(), "a folder is not a file");
        assert!(read_target(&dir.path().join("none")).unwrap().is_none());
    }

    // ─── is_real_drift: self-healing drift detection ──────────────────
    #[test]
    fn test_is_real_drift_no_base_is_not_drift() {
        // never deployed (no sync-base) → fresh deploy, not drift
        assert!(!is_real_drift(None, Some("x"), "x"));
    }

    #[test]
    fn test_is_real_drift_base_equals_target_is_not_drift() {
        // target matches last deploy → normal update of new render, not drift
        assert!(!is_real_drift(Some("x"), Some("x"), "new-render"));
    }

    #[test]
    fn test_is_real_drift_render_caught_up_to_target_is_not_drift() {
        // sync-base stale, BUT render now equals the (locally-edited) target →
        // source caught up; writing render is a no-op → self-heal, not drift.
        // This is the phantom-drift case (mannaminne-ingest plist, 2026-06-29).
        assert!(!is_real_drift(Some("old-render"), Some("new"), "new"));
    }

    #[test]
    fn test_is_real_drift_genuine_local_edit_is_drift() {
        // target differs from BOTH base and render → real local edit to preserve
        assert!(is_real_drift(Some("old"), Some("local-edit"), "new-render"));
    }

    #[test]
    fn test_is_real_drift_missing_target_is_not_drift() {
        assert!(!is_real_drift(Some("x"), None, "x"));
    }
}
