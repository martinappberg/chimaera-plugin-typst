//! The document view as a `ui/1` tree, from what the glue knows of a
//! document. Pure (tested natively): the look lives here.
//!
//! ```text
//! [● 1 error] 0.3 s · your typst   [Split|Source|PDF] [Ask agent to fix] [Log] [Save PDF] [Build]
//! ⚠ notice, only when something needs the user (a stop, an old typst)
//! editor                              │ PDF
//!                                     │ PROBLEMS  1 error
//! ```

use chimaera_plugin_api::serde_json::{json, Value};

/// What the view shows of one document.
pub struct Doc<'a> {
    /// The file the view opened (a part, or the main file).
    pub file: &'a str,
    pub main: &'a str,
    /// `split`, `source` or `pdf`.
    pub layout: &'a str,
    pub narrow: bool,
    /// What runs now ("Building…", "Installing siunitx…").
    pub busy: Option<String>,
    /// The last build: `new`, `ok`, `errors`, `failed`.
    pub state: &'a str,
    pub errors: u64,
    pub warnings: u64,
    pub ms: Option<u64>,
    /// `path` (the host's typst) or `tool:typst`.
    pub from: Option<&'a str>,
    pub has_pdf: bool,
    /// What the last build printed (`output:.jobs/<id>/stderr.log`).
    pub log: Option<String>,
    /// No typst anywhere: the install offer.
    pub no_engine: bool,
    /// `{tone, title, text, install?, log?}`: something the user should act on.
    pub notice: Option<&'a Value>,
    /// The document's key (its problems' surface key).
    pub key: String,
    pub pdf: String,
    pub beside: String,
}

fn plural(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The status pill and the detail beside it.
pub fn status(d: &Doc) -> Value {
    let (state, text) = if let Some(busy) = &d.busy {
        ("busy", busy.clone())
    } else if d.no_engine {
        ("warn", "No Typst".to_string())
    } else {
        match d.state {
            "ok" => ("ok", "Built".to_string()),
            "errors" => ("bad", plural(d.errors, "error")),
            "failed" => ("bad", "Build stopped".to_string()),
            _ => ("idle", "Not built yet".to_string()),
        }
    };
    let mut detail: Vec<String> = Vec::new();
    if d.no_engine && d.busy.is_none() {
        // Nothing of an older build: it would read as if one just ran.
        return json!({"type": "status", "state": state, "text": text,
                      "detail": "typst wasn't found on this host"});
    }
    if d.busy.is_none() && d.state == "ok" {
        if d.warnings > 0 {
            detail.push(plural(d.warnings, "warning"));
        }
        if let Some(ms) = d.ms {
            detail.push(format!("{:.1} s", ms as f64 / 1000.0));
        }
    } else if d.busy.is_none() && d.state == "errors" && d.warnings > 0 {
        detail.push(plural(d.warnings, "warning"));
    }
    match d.from {
        Some("tool:typst") => detail.push("the plugin's Typst".into()),
        Some("path") => detail.push("your typst".into()),
        _ => {}
    }
    if d.main != d.file {
        detail.push(format!("part of {}", d.main));
    }
    json!({"type": "status", "state": state, "text": text, "detail": detail.join(" · ")})
}

fn button(label: &str, action: &str, payload: Value, icon: &str) -> Value {
    json!({"type": "button", "label": label, "action": action, "payload": payload, "icon": icon})
}

fn toolbar(d: &Doc) -> Value {
    let busy = d.busy.is_some();
    let mut right: Vec<Value> = Vec::new();
    if !d.narrow {
        right.push(
            json!({"type": "segmented", "name": "layout", "label": "Layout", "value": d.layout,
            "action": "layout", "payload": {"file": d.file},
            "options": [
                {"value": "split", "label": "Split", "title": "Source and PDF side by side"},
                {"value": "source", "label": "Source", "title": "The source only"},
                {"value": "pdf", "label": "PDF", "title": "The PDF only"},
            ]}),
        );
    }
    if d.errors > 0 && !busy && d.state == "errors" {
        let mut b = button(
            "Ask agent to fix",
            "ask-agent",
            json!({"file": d.main, "text": format!(
                "Fix the {} in {} (compile_typst lists them)",
                plural(d.errors, "compile error"), d.main
            )}),
            "bolt",
        );
        b["title"] = json!("Put the errors in front of an agent");
        right.push(b);
    }
    if let (Some(log), "failed") = (&d.log, d.state) {
        let mut b = button("Log", "open-file", json!({"file": log}), "file");
        b["title"] = json!("What typst printed");
        right.push(b);
    }
    if d.has_pdf {
        let mut b = button(
            "Save PDF",
            "save-to-workspace",
            json!({"from": d.pdf, "to": d.beside}),
            "download",
        );
        b["title"] = json!(format!("Copy the PDF into the project as {}", d.beside));
        right.push(b);
    }
    let mut build = button(
        if busy { "Building…" } else { "Build" },
        "build",
        json!({"main": d.main}),
        "play",
    );
    // Never held for a missing typst: the user may just have loaded one.
    build["disabled"] = json!(busy);
    right.push(build);
    json!({"type": "row", "align": "between", "gap": "small", "children": [
        status(d),
        {"type": "row", "gap": "small", "children": right},
    ]})
}

fn no_engine_text() -> &'static str {
    "Chimaera looked on the PATH your terminals get, including your environment prelude. Install the official Typst binary into this plugin's own folder (nothing else on the system changes), or load your own in Environment settings and build again."
}

fn install_button() -> Value {
    json!({"type": "button", "label": "Install Typst (17 MB)", "action": "install-tool",
           "payload": {"tool": "typst"}, "icon": "download", "tone": "accent"})
}

fn notice(d: &Doc) -> Option<Value> {
    if d.no_engine && d.has_pdf && d.busy.is_none() {
        return Some(
            json!({"type": "callout", "tone": "warn", "title": "No Typst on this host",
            "text": no_engine_text(), "actions": [install_button()]}),
        );
    }
    let n = d.notice?;
    let mut actions = Vec::new();
    if n["install"].as_bool() == Some(true) {
        actions.push(install_button());
    }
    if let (Some(log), true) = (&d.log, n["log"].as_bool() == Some(true)) {
        actions.push(button(
            "Open log",
            "open-file",
            json!({"file": log}),
            "file",
        ));
    }
    let mut c = json!({"type": "callout", "tone": n["tone"].as_str().unwrap_or("warn"),
                       "text": n["text"].as_str().unwrap_or("")});
    if let Some(t) = n["title"].as_str() {
        c["title"] = json!(t);
    }
    if !actions.is_empty() {
        c["actions"] = json!(actions);
    }
    Some(c)
}

fn problems(d: &Doc) -> Value {
    json!({"type": "diagnostics", "key": d.key, "quiet": true, "compact": true})
}

/// The result side: the PDF (kept while a new build runs), or why there is
/// none yet.
fn result(d: &Doc) -> Value {
    if d.no_engine && !d.has_pdf && d.busy.is_none() {
        return json!({"type": "empty", "title": "No Typst on this host", "text": no_engine_text(),
            "action": {"label": "Install Typst (17 MB)", "action": "install-tool", "payload": {"tool": "typst"}}});
    }
    if d.has_pdf {
        return json!({"type": "stack", "gap": "small", "children": [{"type": "pdf", "src": d.pdf}, problems(d)]});
    }
    if let Some(busy) = &d.busy {
        return json!({"type": "stack", "gap": "small", "children": [
            {"type": "empty", "title": busy, "text": "The PDF appears here when the first build finishes."},
            problems(d),
        ]});
    }
    json!({"type": "stack", "gap": "small", "children": [
        {"type": "empty", "title": "No PDF yet",
         "text": if d.state == "new" { "Build the document to see it here." } else { "The last build made no PDF: its problems are below." },
         "action": {"label": "Build", "action": "build", "payload": {"main": d.main}}},
        problems(d),
    ]})
}

pub fn tree(d: &Doc) -> Value {
    let editor = json!({"type": "editor", "path": d.file});
    let body = if d.narrow {
        json!({"type": "tabs", "tabs": [
            {"title": "PDF", "children": [result(d)]},
            {"title": "Source", "children": [editor]},
        ]})
    } else {
        match d.layout {
            "source" => json!({"type": "stack", "gap": "small", "children": [editor, problems(d)]}),
            "pdf" => result(d),
            _ => json!({"type": "split", "ratio": 0.5, "children": [editor, result(d)]}),
        }
    };
    let mut children = vec![toolbar(d)];
    if let Some(n) = notice(d) {
        children.push(n);
    }
    children.push(body);
    json!({"ui": "1", "root": {"type": "stack", "gap": "small", "children": children}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc<'a>(state: &'a str) -> Doc<'a> {
        Doc {
            file: "report.typ",
            main: "report.typ",
            layout: "split",
            narrow: false,
            busy: None,
            state,
            errors: 0,
            warnings: 0,
            ms: None,
            from: Some("path"),
            has_pdf: false,
            log: Some("output:.jobs/j-1/stderr.log".into()),
            no_engine: false,
            notice: None,
            key: "k-report".into(),
            pdf: "output:k-report/report.pdf".into(),
            beside: "report.pdf".into(),
        }
    }

    fn find<'v>(v: &'v Value, kind: &str, out: &mut Vec<&'v Value>) {
        if v["type"] == kind {
            out.push(v);
        }
        match v {
            Value::Object(o) => o.values().for_each(|c| find(c, kind, out)),
            Value::Array(a) => a.iter().for_each(|c| find(c, kind, out)),
            _ => {}
        }
    }

    fn all<'v>(v: &'v Value, kind: &str) -> Vec<&'v Value> {
        let mut out = Vec::new();
        find(v, kind, &mut out);
        out
    }

    #[test]
    fn a_good_build() {
        let mut d = doc("ok");
        d.ms = Some(300);
        d.has_pdf = true;
        let t = tree(&d);
        let s = all(&t, "status")[0];
        assert_eq!(
            (s["state"].as_str(), s["text"].as_str()),
            (Some("ok"), Some("Built"))
        );
        assert_eq!(s["detail"], "0.3 s · your typst");
        let labels: Vec<_> = all(&t, "button")
            .iter()
            .map(|b| b["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, vec!["Save PDF", "Build"]);
        assert_eq!(all(&t, "diagnostics")[0]["key"], "k-report");
    }

    #[test]
    fn errors_and_failures() {
        let mut d = doc("errors");
        d.errors = 1;
        let t = tree(&d);
        assert_eq!(all(&t, "status")[0]["text"], "1 error");
        assert!(all(&t, "button").iter().any(|b| b["action"] == "ask-agent"));
        let n = json!({"tone": "bad", "title": "The build stopped", "text": "x", "log": true});
        let mut d = doc("failed");
        d.notice = Some(&n);
        let t = tree(&d);
        assert_eq!(all(&t, "callout")[0]["actions"][0]["action"], "open-file");
        assert!(all(&t, "button").iter().any(|b| b["label"] == "Log"));
    }

    #[test]
    fn no_typst() {
        let mut d = doc("new");
        d.no_engine = true;
        let t = tree(&d);
        assert_eq!(all(&t, "empty")[0]["action"]["payload"]["tool"], "typst");
        assert_eq!(
            all(&t, "status")[0]["detail"],
            "typst wasn't found on this host"
        );
        d.has_pdf = true;
        let t = tree(&d);
        assert_eq!(
            all(&t, "callout")[0]["actions"][0]["action"],
            "install-tool"
        );
    }

    #[test]
    fn layouts() {
        let mut d = doc("ok");
        d.layout = "pdf";
        assert!(all(&tree(&d), "editor").is_empty());
        d.narrow = true;
        assert_eq!(all(&tree(&d), "tabs").len(), 1);
    }
}
