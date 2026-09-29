//! Typst's short diagnostics (`--diagnostic-format short`), read from a
//! build's stderr: `path:line:col: error: message`, `hint:` lines after the
//! one they explain, and errors with no place (`error: failed to write PDF
//! file (…)`). Pure: the plugin's glue reads the log and publishes.

/// One problem at a place in the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    /// Workspace-relative (the build runs in the workspace root).
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// `error` or `warning`.
    pub severity: &'static str,
    pub message: String,
}

/// What a build printed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub diags: Vec<Diag>,
    /// Errors with no place in the workspace: a failed write, an old typst
    /// refusing an argument, a problem inside a downloaded package.
    pub general: Vec<String>,
}

impl Parsed {
    pub fn errors(&self) -> usize {
        self.diags.iter().filter(|d| d.severity == "error").count()
    }
    pub fn warnings(&self) -> usize {
        self.diags
            .iter()
            .filter(|d| d.severity == "warning")
            .count()
    }
}

/// At most this many diagnostics are kept (the host keeps ≤ 200 per file).
pub const DIAGS_MAX: usize = 500;
const GENERAL_MAX: usize = 20;
const MESSAGE_MAX: usize = 1000;

fn clip(text: &str) -> String {
    if text.len() <= MESSAGE_MAX {
        return text.to_string();
    }
    let mut end = MESSAGE_MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// A place Typst printed as one the workspace has: relative, not a
/// package (`@preview/…`), not above the root.
fn workspace_path(path: &str) -> Option<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    if path.is_empty() || path.starts_with('/') || path.starts_with('@') || path.starts_with("..") {
        return None;
    }
    Some(path.to_string())
}

/// `path:line:col` → its parts (the path may itself hold `:`).
fn place(text: &str) -> Option<(&str, u32, u32)> {
    let mut parts = text.rsplitn(3, ':');
    let column = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    let path = parts.next()?;
    Some((path, line, column))
}

pub fn parse(stderr: &str) -> Parsed {
    let mut out = Parsed::default();
    // What a `hint:` line attaches to: a diagnostic, or a general line.
    enum Last {
        None,
        Diag,
        General,
    }
    let mut last = Last::None;
    for raw in stderr.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if let Some(hint) = trimmed.strip_prefix("hint: ") {
            let target = match last {
                Last::Diag => out.diags.last_mut().map(|d| &mut d.message),
                Last::General => out.general.last_mut(),
                Last::None => None,
            };
            if let Some(message) = target {
                *message = clip(&format!("{message} (hint: {hint})"));
            }
            continue;
        }
        let found = [(": error: ", "error"), (": warning: ", "warning")]
            .into_iter()
            .find_map(|(marker, severity)| {
                line.find(marker).map(|at| (at, marker.len(), severity))
            });
        if let Some((at, len, severity)) = found {
            let message = &line[at + len..];
            match place(&line[..at]).and_then(|(p, l, c)| Some((workspace_path(p)?, l, c))) {
                Some((file, line_no, column)) if line_no >= 1 => {
                    if out.diags.len() < DIAGS_MAX {
                        out.diags.push(Diag {
                            file,
                            line: line_no,
                            column: column.max(1),
                            severity,
                            message: clip(message),
                        });
                        last = Last::Diag;
                    }
                }
                _ => {
                    if severity == "error" && out.general.len() < GENERAL_MAX {
                        out.general.push(clip(line));
                        last = Last::General;
                    }
                }
            }
            continue;
        }
        if let Some(message) = trimmed.strip_prefix("error: ") {
            if out.general.len() < GENERAL_MAX {
                out.general.push(clip(message));
                last = Last::General;
            }
            continue;
        }
        last = Last::None;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_errors_and_warnings() {
        let p = parse(
            "main.typ:3:7: error: unknown variable: unknownfn\n\
             sub/ch.typ:1:16: warning: unknown font family: nosuchfontxyz\n",
        );
        assert_eq!(
            p.diags,
            vec![
                Diag {
                    file: "main.typ".into(),
                    line: 3,
                    column: 7,
                    severity: "error",
                    message: "unknown variable: unknownfn".into()
                },
                Diag {
                    file: "sub/ch.typ".into(),
                    line: 1,
                    column: 16,
                    severity: "warning",
                    message: "unknown font family: nosuchfontxyz".into()
                },
            ]
        );
        assert_eq!((p.errors(), p.warnings()), (1, 1));
        assert!(p.general.is_empty());
    }

    #[test]
    fn hints_join_the_problem_they_explain() {
        let p = parse(
            "main.typ:2:1: error: expected expression\n  hint: try adding a closing bracket\n",
        );
        assert_eq!(
            p.diags[0].message,
            "expected expression (hint: try adding a closing bracket)"
        );
    }

    #[test]
    fn errors_with_no_place_are_general() {
        let p = parse(
            "error: failed to write PDF file (No such file or directory (os error 2))\n\
             error: unexpected argument '--deps-format' found\n",
        );
        assert!(p.diags.is_empty());
        assert_eq!(p.general.len(), 2);
        assert!(p.general[1].contains("--deps-format"));
    }

    #[test]
    fn a_package_or_outside_file_is_not_a_workspace_place() {
        let p = parse(
            "pkg.typ:1:8: error: failed to download package (https://packages.typst.org/preview/cetz-0.3.4.tar.gz: Proxy failed to connect)\n\
             @preview/cetz:0.3.4/src/lib.typ:4:2: error: something inside\n\
             ../other/x.typ:1:1: error: above the root\n\
             /abs/y.typ:1:1: error: absolute\n",
        );
        assert_eq!(p.diags.len(), 1);
        assert!(p.diags[0].message.contains("failed to download package"));
        assert_eq!(p.general.len(), 3);
    }

    #[test]
    fn a_path_with_a_colon_keeps_it() {
        let p = parse("notes: draft.typ:10:2: error: oops\n");
        assert_eq!(p.diags[0].file, "notes: draft.typ");
        assert_eq!((p.diags[0].line, p.diags[0].column), (10, 2));
    }

    #[test]
    fn noise_is_ignored() {
        let p = parse("compiling…\n\nwarning: something general\n");
        assert!(p.diags.is_empty() && p.general.is_empty());
    }
}
