//! The report as one self-contained HTML file: the template with the data (safely) injected at
//! `DATA_MARKER` and the embedded fonts at `FONT_MARKER`.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::types::WeeklyReport;
use crate::claude::paths::reports_dir;

/// Replaced by the report's `<script>` elements; a template needs it exactly once.
pub const DATA_MARKER: &str = "<!--__ASM_REPORT_DATA__-->";
/// Replaced (once) by the `@font-face` rules; a template without it gets none.
pub const FONT_MARKER: &str = "/*__ASM_FONT_FACES__*/";
/// The `id` of the JSON `<script>` element.
pub const DATA_ELEMENT_ID: &str = "asm-weekly-report-data";

pub const DEFAULT_TEMPLATE: &str = include_str!("template.html");
/// `@font-face` rules with Inter and JetBrains Mono inlined, written by the build script; only a
/// comment when the fonts were not downloaded (`make fonts`).
pub const FONT_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/report_fonts.css"));

/// The HTML of `report`: `custom_template` or the built-in one.
pub fn render_html(report: &WeeklyReport, custom_template: Option<&str>) -> Result<String> {
    let template = custom_template.unwrap_or(DEFAULT_TEMPLATE);
    match template.matches(DATA_MARKER).count() {
        1 => {}
        0 => bail!("the template has no data marker {DATA_MARKER}"),
        n => bail!("the template has the data marker {DATA_MARKER} {n} times, want once"),
    }
    // fonts first: nothing in the data may be taken for a marker
    let template = template.replacen(FONT_MARKER, FONT_CSS, 1);
    Ok(template.replacen(DATA_MARKER, &data_scripts(report)?, 1))
}

/// The JSON element and the line that makes it `window.__ASM_REPORT__`.
fn data_scripts(report: &WeeklyReport) -> Result<String> {
    let json = script_safe(&serde_json::to_string(report)?);
    Ok(format!(
        "<script id=\"{DATA_ELEMENT_ID}\" type=\"application/json\">{json}</script>\n\
         <script>window.__ASM_REPORT__=JSON.parse(document.getElementById(\"{DATA_ELEMENT_ID}\").textContent);</script>"
    ))
}

/// JSON that cannot close or open anything inside a `<script>` element: `<`, `>` and `&` (and
/// the two line separators) as `\u` escapes, which JSON reads back to the same strings. They can
/// only be inside strings, so replacing them in the whole text is safe.
pub fn script_safe(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// Write the HTML to `out`, or beside the index to `reports/weekly-<week>.html`, or
/// `weekly-<week>-redacted.html` for a redacted report, so the one to share never replaces the
/// one with the names (hiding the amounts alone keeps the name); the file is replaced whole.
pub fn write_weekly_report(index_path: &Path, report: &WeeklyReport, out: Option<&Path>, custom_template: Option<&str>) -> Result<PathBuf> {
    let html = render_html(report, custom_template)?;
    let path = match out {
        Some(path) => path.to_path_buf(),
        None => {
            let suffix = if report.redacted { "-redacted" } else { "" };
            reports_dir(index_path).join(format!("weekly-{}{suffix}.html", report.meta.iso_week))
        }
    };
    write_file(&path, html.as_bytes())?;
    Ok(path)
}

/// Write `bytes` to `path` through a temporary file beside it, creating its directory.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let name = path.file_name().with_context(|| format!("{} is not a file path", path.display()))?;
    let temp = parent.join(format!(".{}.{}.tmp", name.to_string_lossy(), std::process::id()));
    let written = std::fs::File::create(&temp)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.with_context(|| format!("write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::testing::Rng;
    use crate::report::types::{ProjectStats, SessionRecord};

    /// The JSON inside the data element of `html`.
    fn injected(html: &str) -> &str {
        let open = format!("<script id=\"{DATA_ELEMENT_ID}\" type=\"application/json\">");
        let start = html.find(&open).expect("data element") + open.len();
        &html[start..start + html[start..].find("</script>").expect("closed")]
    }

    fn report_with(title: &str, project: &str) -> WeeklyReport {
        let mut report = WeeklyReport::default();
        report.meta.iso_week = "2026-W49".into();
        report.sessions.most_expensive.push(SessionRecord { title: title.into(), project: project.into(), ..Default::default() });
        report.projects.push(ProjectStats { name: project.into(), ..Default::default() });
        report
    }

    fn assert_injection_holds(title: &str, project: &str) {
        let report = report_with(title, project);
        let template = format!("<html><head><style>{FONT_MARKER}</style></head><body>{DATA_MARKER}<script>1</script></body></html>");
        let html = render_html(&report, Some(&template)).unwrap();
        // the template's own script, the data element and the line that mounts it
        let without_fonts = html.replace(FONT_CSS, "");
        assert_eq!(without_fonts.matches("</script").count(), 3, "{title:?} {project:?}");
        assert_eq!(without_fonts.matches("<script").count(), 3);
        assert!(!injected(&html).contains('<') && !injected(&html).contains('>'));
        let back: serde_json::Value = serde_json::from_str(injected(&html)).unwrap();
        assert_eq!(back, serde_json::to_value(&report).unwrap());
        assert_eq!(back["sessions"]["most_expensive"][0]["title"], title);
        assert_eq!(back["projects"][0]["name"], project);
    }

    #[test]
    fn titles_and_project_names_cannot_close_the_data_script() {
        assert_injection_holds("</script><script>alert(1)</script>", "<!--<script>");
        assert_injection_holds("</SCRIPT >&lt; & \u{2028}\u{2029}", "a\"b\\c\n</scr");
        assert_injection_holds(FONT_MARKER, DATA_MARKER);
    }

    #[test]
    fn any_title_and_project_name_survive_the_injection() {
        let pieces = ["<", ">", "&", "/", "script", "<!--", "-->", "\"", "'", "\\", "\n", "\r", "\t", "\u{0}", "\u{2028}", "\u{2029}", "周报", "🚀", " ", "$", "$1", "__ASM_REPORT_DATA__", "*/", "u003c"];
        let mut rng = Rng::new(0x5eed_3);
        for _ in 0..600 {
            let mut text = || (0..rng.below(8)).map(|_| pieces[rng.below(pieces.len() as u64) as usize]).collect::<String>();
            assert_injection_holds(&text(), &text());
        }
    }

    #[test]
    fn a_template_needs_the_data_marker_once_and_may_have_no_font_marker() {
        let report = report_with("t", "p");
        assert!(render_html(&report, Some("<html></html>")).unwrap_err().to_string().contains(DATA_MARKER));
        let twice = format!("{DATA_MARKER}{DATA_MARKER}");
        assert!(render_html(&report, Some(&twice)).is_err());
        let plain = render_html(&report, Some(&format!("<style></style>{DATA_MARKER}"))).unwrap();
        assert!(!plain.contains("@font-face") && !plain.contains("fonts not embedded"));
        let with_fonts = render_html(&report, Some(&format!("<style>{FONT_MARKER}</style>{DATA_MARKER}"))).unwrap();
        assert!(with_fonts.contains(FONT_CSS) && !with_fonts.contains(FONT_MARKER));
    }

    #[test]
    fn the_built_in_template_has_both_markers_and_loads_nothing_from_the_network() {
        assert_eq!(DEFAULT_TEMPLATE.matches(DATA_MARKER).count(), 1);
        assert_eq!(DEFAULT_TEMPLATE.matches(FONT_MARKER).count(), 1);
        for external in ["http://", "https://", "src=\"//", "@import"] {
            assert!(!DEFAULT_TEMPLATE.contains(external), "{external}");
        }
        render_html(&report_with("t", "p"), None).unwrap();
    }

    /// Titles, project and model names are untrusted: the built-in template puts every value in
    /// as a text node, so nothing in it parses strings as HTML or code. (The behaviour for any
    /// data is checked in a browser by `scripts/report-template/fuzz.sh`.)
    #[test]
    fn the_built_in_template_never_parses_data_as_markup_or_code() {
        for sink in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "setTimeout('", "setTimeout(\"", "javascript:"] {
            assert!(!DEFAULT_TEMPLATE.contains(sink), "{sink}");
        }
        // the eight pages, and the hook the browser check renders through
        assert!(DEFAULT_TEMPLATE.contains("window.__ASM_RENDER_REPORT__ = render"));
        assert!(DEFAULT_TEMPLATE.contains("[page1, page2, page3, page4, page5, page6, page7, page8]"));
    }

    /// When the build had the fonts (`make fonts`), the rules inline both families with their
    /// licence, and nothing in them can end the `<style>` element.
    #[test]
    fn the_font_rules_are_inline_or_absent() {
        assert!(!FONT_CSS.contains("</"));
        if FONT_CSS.contains("@font-face") {
            for needed in ["font-family:'Inter'", "font-family:'JetBrains Mono'", "SIL OPEN FONT LICENSE", "Inter Project Authors", "JetBrains Mono Project Authors", "data:font/woff2;base64,"] {
                assert!(FONT_CSS.contains(needed), "{needed}");
            }
            assert!(!FONT_CSS.contains("http://fonts") && !FONT_CSS.contains("url(http"));
        }
    }

    #[test]
    fn a_report_is_written_beside_the_index_unless_a_path_is_given() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("data").join("index-multi.sqlite");
        let report = report_with("t", "p");
        let path = write_weekly_report(&index, &report, None, None).unwrap();
        assert_eq!(path, tmp.path().join("data/reports/weekly-2026-W49.html"));
        assert!(std::fs::read_to_string(&path).unwrap().contains(DATA_ELEMENT_ID));
        let out = tmp.path().join("deep/er/out.html");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(&out, "old").unwrap();
        assert_eq!(write_weekly_report(&index, &report, Some(&out), None).unwrap(), out);
        assert!(std::fs::read_to_string(&out).unwrap().contains(DATA_ELEMENT_ID));
        // no temporary file stays behind
        assert_eq!(std::fs::read_dir(out.parent().unwrap()).unwrap().count(), 1);
    }

    /// A redacted report gets its own name, so it never replaces the one with the names in it
    /// (and the one to share is told apart at a glance); a path given is used as it is.
    #[test]
    fn a_redacted_report_is_written_beside_the_plain_one_not_over_it() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("data").join("index-multi.sqlite");
        let plain = write_weekly_report(&index, &report_with("t", "p"), None, None).unwrap();
        let mut redacted = report_with("t", "p");
        redacted.redacted = true;
        let path = write_weekly_report(&index, &redacted, None, None).unwrap();
        assert_eq!(path, tmp.path().join("data/reports/weekly-2026-W49-redacted.html"));
        assert!(plain.exists() && path.exists(), "both stay");
        // hiding the amounts alone does not rename it
        let mut hidden = report_with("t", "p");
        hidden.hide_cost = true;
        assert_eq!(write_weekly_report(&index, &hidden, None, None).unwrap(), plain);
        let out = tmp.path().join("share.html");
        assert_eq!(write_weekly_report(&index, &redacted, Some(&out), None).unwrap(), out);
    }
}
