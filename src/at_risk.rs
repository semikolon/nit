//! What a deploy would lose from a file it writes over.
//!
//! Every place that writes a rendered template over a file on disk asks here first:
//! the commit gate shows it and stops, `nit update` leaves the file alone, `nit apply`
//! and `nit bootstrap` replace it. All of them keep a copy for `nit pick`. Until
//! 2026-12-12 only the commit asked about a file nit never wrote; the nightly, `nit
//! apply` and bootstrap replaced such a file with nothing kept. And every path read a
//! file that is not text as "nothing there", so it was replaced unseen: `defaults
//! write` turns a plist into Apple's binary form.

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

    /// One line saying what the file is, before the diff.
    pub(crate) fn headline(&self) -> String {
        let binary = if self.is_text() {
            ""
        } else {
            ", not plain text, so shown only in part"
        };
        if self.never_written() {
            format!(
                "{} exists and nit never wrote it; the template would replace it (+ lines are in the file now{binary}):",
                self.rel
            )
        } else {
            format!(
                "{} was edited since nit last wrote it; the template would replace these edits{binary}:",
                self.rel
            )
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
    /// printed `diff()` calls this: nothing else counts as a look.
    pub(crate) fn record_seen(&self) {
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
