//! A document: its main file, where its build goes, and how its state reads.
//! Pure, so it runs natively under `cargo test`.

use std::collections::BTreeMap;

/// FNV-1a, 64-bit: a stable short name for a path (no crypto needed: it
/// only keeps two documents' build folders apart).
fn fnv1a(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// `sub/report.typ` → `report`.
pub fn stem(main: &str) -> &str {
    let name = main.rsplit('/').next().unwrap_or(main);
    name.strip_suffix(".typ").unwrap_or(name)
}

/// The document's build folder in the output folder: `3f9a2c1e-report`.
pub fn key(main: &str) -> String {
    let safe: String = stem(main)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("{:08x}-{safe}", fnv1a(main) as u32)
}

/// Where the PDF is, as screens and surfaces name it.
pub fn pdf(main: &str) -> String {
    format!("output:{}/{}.pdf", key(main), stem(main))
}

/// Where **Save PDF beside source** puts it: `sub/report.pdf`.
pub fn beside(main: &str) -> String {
    match main.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{}.pdf", stem(main)),
        None => format!("{}.pdf", stem(main)),
    }
}

/// The main file for `file`: a document that read it in its last build
/// (a chapter `#include`d by `report.typ`), else the file itself.
pub fn main_for(file: &str, inputs: &BTreeMap<String, Vec<String>>) -> String {
    inputs
        .iter()
        .find(|(main, read)| main.as_str() != file && read.iter().any(|r| r == file))
        .map(|(main, _)| main.clone())
        .unwrap_or_else(|| file.to_string())
}

/// A build's result in words for the status line.
pub fn result_words(errors: usize, warnings: usize, duration_ms: u64) -> String {
    let secs = duration_ms as f64 / 1000.0;
    match (errors, warnings) {
        (0, 0) => format!("built in {secs:.1} s"),
        (0, w) => format!("built in {secs:.1} s · {w} warning{}", plural(w)),
        (e, 0) => format!("{e} error{}", plural(e)),
        (e, w) => format!("{e} error{} · {w} warning{}", plural(e), plural(w)),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// A job's stderr says the program is too old for an argument we pass.
pub fn too_old(general: &[String]) -> bool {
    general
        .iter()
        .any(|g| g.contains("unexpected argument") || g.contains("unrecognized"))
}

/// The program wasn't found (the host's refusal of `job-start`).
pub fn not_found(err: &str) -> bool {
    err.contains("was not found") || err.contains("is not installed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_and_apart() {
        assert_eq!(key("report.typ"), key("report.typ"));
        assert_ne!(key("a/report.typ"), key("b/report.typ"));
        assert!(key("a/report.typ").ends_with("-report"));
        assert!(key("a/my report!.typ").ends_with("-my_report_"));
        assert_eq!(
            pdf("a/report.typ"),
            format!("output:{}/report.pdf", key("a/report.typ"))
        );
    }

    #[test]
    fn beside_the_source() {
        assert_eq!(beside("report.typ"), "report.pdf");
        assert_eq!(beside("docs/sub/report.typ"), "docs/sub/report.pdf");
    }

    #[test]
    fn a_chapter_builds_its_document() {
        let mut inputs = BTreeMap::new();
        inputs.insert(
            "report.typ".to_string(),
            vec!["report.typ".to_string(), "ch/intro.typ".to_string()],
        );
        assert_eq!(main_for("ch/intro.typ", &inputs), "report.typ");
        assert_eq!(main_for("report.typ", &inputs), "report.typ");
        assert_eq!(main_for("other.typ", &inputs), "other.typ");
    }

    #[test]
    fn words() {
        assert_eq!(result_words(0, 0, 1234), "built in 1.2 s");
        assert_eq!(result_words(0, 2, 500), "built in 0.5 s · 2 warnings");
        assert_eq!(result_words(1, 0, 500), "1 error");
        assert_eq!(result_words(3, 1, 500), "3 errors · 1 warning");
        assert!(too_old(&[
            "unexpected argument '--deps-format' found".into()
        ]));
        assert!(not_found("typst was not found on this host's PATH"));
    }
}
