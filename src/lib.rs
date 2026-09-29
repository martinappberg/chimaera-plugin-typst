//! Typst for Chimaera (plugin API 0.2): `.typ` opens as source beside its
//! PDF; a save, an agent's edit or the Build button runs `typst compile` as
//! a job the host limits; its stderr becomes `diagnostics/1` (editor marks,
//! the problems list) and `output/1` (the status); `compile_typst` lets an
//! agent build and read the errors in one call.
//!
//! State (the host's, per workspace, 64 KiB): `builds` (per main file: the
//! running job, a pending rebuild, the last result, when it was last shown)
//! and `inputs` (per main file: what its last build read, which is the
//! watch set and how a chapter finds its document).

use std::collections::BTreeMap;

use chimaera_plugin_api::serde_json::{json, Map, Value};
use chimaera_plugin_api::{
    host, platform, Context, Event, JobEnd, Level, Plugin, ToolDef, ToolResult,
};

pub mod diag;
pub mod doc;
pub mod view;

struct Typst;

type Obj = Map<String, Value>;

/// Documents whose state is kept (the most recently touched).
const DOCS_KEPT: usize = 12;
/// Inputs kept per document (and 256 watched across them, the host's cap).
const INPUTS_KEPT: usize = 120;
const WATCH_MAX: usize = 256;
/// A document counts as open this long after it was last drawn.
const OPEN_MS: u64 = 10 * 60 * 1000;
const LOG_CAP: u32 = 1 << 20;

fn setting_bool(cx: &Context, key: &str, default: bool) -> bool {
    platform::setting(cx, key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn get(cx: &Context, key: &str) -> Value {
    host::state_get(cx, key)
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}))
}

fn put(cx: &Context, key: &str, value: &Value) {
    if let Err(err) = host::state_put(cx, key, value) {
        host::log(Level::Warn, &format!("typst: state {key} not kept: {err}"));
    }
}

/// Keep the newest `DOCS_KEPT` entries of a per-document map, by `touched`.
fn trim(map: &mut Obj) {
    while map.len() > DOCS_KEPT {
        let oldest = map
            .iter()
            .min_by_key(|(_, v)| v["touched"].as_u64().unwrap_or(0))
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                map.remove(&k);
            }
            None => break,
        }
    }
}

fn builds(cx: &Context) -> Obj {
    get(cx, "builds").as_object().cloned().unwrap_or_default()
}

fn save_builds(cx: &Context, mut map: Obj) {
    trim(&mut map);
    put(cx, "builds", &Value::Object(map));
}

fn inputs(cx: &Context) -> BTreeMap<String, Vec<String>> {
    get(cx, "inputs")
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let list = v
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    (k.clone(), list)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Start a build of `main` (or mark one pending behind the running one).
/// The job id it runs as, or why it can't.
fn build(cx: &Context, main: &str, by: &str) -> Result<String, String> {
    let mut all = builds(cx);
    let entry = all.entry(main.to_string()).or_insert_with(|| json!({}));
    if let Some(job) = entry["job"].as_str().map(str::to_string) {
        entry["pending"] = json!(true);
        save_builds(cx, all);
        return Ok(job);
    }
    let roots = platform::roots(cx);
    let key = doc::key(main);
    // Typst writes into an existing folder only.
    platform::output_write(cx, &format!("{key}/.keep"), b"")?;
    let out = format!("{}/{key}", roots.output.trim_end_matches('/'));
    let pdf = format!("{out}/{}.pdf", doc::stem(main));
    let mut spec = json!({
        "program": "typst",
        "args": [
            "compile", main, pdf,
            "--root", roots.workspace,
            "--diagnostic-format", "short",
            "--jobs", "2",
            "--deps", format!("{out}/deps.json"), "--deps-format", "json",
        ],
        "label": format!("Typst: {main}"),
        "priority": by,
        "wall_s": platform::setting(cx, "timeout_s").and_then(|v| v.as_u64()).unwrap_or(60),
    });
    if setting_bool(cx, "use_plugin_typst", false) {
        spec["prefer"] = json!("tool:typst");
    }
    let now = host::now_ms();
    let entry = all.entry(main.to_string()).or_insert_with(|| json!({}));
    entry["touched"] = json!(now);
    match platform::job_start(cx, &spec) {
        Ok(job) => {
            entry["job"] = json!(job);
            entry["pending"] = json!(false);
            entry["by"] = json!(by);
            entry["started"] = json!(now);
            if let Some(o) = entry.as_object_mut() {
                o.remove("missing");
                o.remove("notice");
            }
            let mut jobs = get(cx, "jobs").as_object().cloned().unwrap_or_default();
            jobs.insert(job.clone(), json!(main));
            while jobs.len() > 32 {
                let first = jobs.keys().next().cloned();
                if let Some(k) = first {
                    jobs.remove(&k);
                }
            }
            put(cx, "jobs", &Value::Object(jobs));
            save_builds(cx, all);
            let _ = platform::publish(
                cx,
                "output/1",
                &key,
                &json!({"source": main, "output": doc::pdf(main), "state": "building", "label": "building…"}),
            );
            platform::invalidate(cx, "document");
            Ok(job)
        }
        Err(err) => {
            if doc::not_found(&err) {
                entry["missing"] = json!(err);
            }
            entry["last_error"] = json!(err);
            save_builds(cx, all);
            platform::invalidate(cx, "document");
            Err(err)
        }
    }
}

/// A build's log read back: what it printed on stderr.
fn stderr_of(cx: &Context, job: &str) -> String {
    platform::output_read(cx, &format!(".jobs/{job}/stderr.log"), 0, LOG_CAP)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn diag_json(d: &diag::Diag) -> Value {
    json!({"file": d.file, "severity": d.severity, "line": d.line, "column": d.column,
           "message": d.message, "source": "typst"})
}

/// A job ended: publish what it found, remember what it read, rebuild if a
/// change came in meanwhile.
fn finish(cx: &Context, end: &JobEnd) {
    let jobs = get(cx, "jobs");
    let Some(main) = jobs[&end.id].as_str().map(str::to_string) else {
        return;
    };
    let key = doc::key(&main);
    let parsed = diag::parse(&stderr_of(cx, &end.id));
    let items: Vec<Value> = parsed.diags.iter().map(diag_json).collect();
    let _ = platform::publish(cx, "diagnostics/1", &key, &json!({"items": items}));
    let from = platform::job_status(cx, &end.id)["from"]
        .as_str()
        .unwrap_or("path")
        .to_string();
    // What the user should act on, beside the problems list.
    let notice: Option<Value> = if end.timed_out {
        Some(json!({"tone": "bad", "title": "The build was stopped",
            "text": "It ran longer than its time limit (a setting): an endless loop, or a very large document.", "log": true}))
    } else if end.exit != Some(0) && parsed.errors() == 0 && doc::too_old(&parsed.general) {
        Some(
            json!({"tone": "warn", "title": "This typst is too old for the plugin",
            "text": "The plugin needs typst 0.13 or newer. Install the plugin's Typst, then turn on Use the plugin's Typst in its settings.", "install": true}),
        )
    } else if end.exit != Some(0) && parsed.errors() == 0 {
        Some(json!({"tone": "bad", "title": "The build stopped",
            "text": parsed.general.first().cloned().unwrap_or_else(|| "typst stopped without saying why.".into()), "log": true}))
    } else {
        None
    };
    let (state, label) = if end.timed_out {
        (
            "failed",
            "took longer than its time limit and was stopped".to_string(),
        )
    } else if end.exit == Some(0) {
        (
            "ok",
            doc::result_words(0, parsed.warnings(), end.duration_ms),
        )
    } else if parsed.errors() > 0 {
        (
            "errors",
            doc::result_words(parsed.errors(), parsed.warnings(), end.duration_ms),
        )
    } else if doc::too_old(&parsed.general) {
        ("failed", "this typst is older than the plugin needs (0.13 or newer): install the plugin's Typst, or turn on Use the plugin's Typst".to_string())
    } else {
        (
            "failed",
            parsed.general.first().cloned().unwrap_or_else(|| {
                format!(
                    "typst stopped (exit {})",
                    end.exit.map_or("none".into(), |c| c.to_string())
                )
            }),
        )
    };
    let _ = platform::publish(
        cx,
        "output/1",
        &key,
        &json!({"source": main, "output": doc::pdf(&main), "state": state, "label": label,
                "finished_ms": host::now_ms(), "log": format!("output:.jobs/{}/stderr.log", end.id)}),
    );
    // What the build read: the watch set, and a chapter's way to its document.
    if let Ok(bytes) = platform::output_read(cx, &format!("{key}/deps.json"), 0, 256 << 10) {
        if let Ok(deps) = chimaera_plugin_api::serde_json::from_slice::<Value>(&bytes) {
            let read: Vec<String> = deps["inputs"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .filter(|p| {
                            !p.starts_with('/') && !p.starts_with("..") && !p.starts_with('@')
                        })
                        .take(INPUTS_KEPT)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            // A file built on its own before is now part of this document:
            // its own results go (they would repeat, or contradict, ours).
            let parts: Vec<String> = read.iter().filter(|p| **p != main).cloned().collect();
            let mut known = builds(cx);
            for part in &parts {
                if known.remove(part).is_some() {
                    let _ = platform::unpublish(cx, "diagnostics/1", &doc::key(part));
                    let _ = platform::unpublish(cx, "output/1", &doc::key(part));
                }
            }
            save_builds(cx, known);
            let mut all = inputs(cx);
            for part in &parts {
                all.remove(part);
            }
            all.insert(main.clone(), read);
            let kept_mains: Vec<String> = builds(cx).keys().cloned().collect();
            all.retain(|m, _| m == &main || kept_mains.contains(m));
            let mut watch: Vec<String> = all.values().flatten().cloned().collect();
            watch.sort();
            watch.dedup();
            watch.truncate(WATCH_MAX);
            let _ = platform::watch(cx, &watch);
            put(cx, "inputs", &json!(all));
        }
    }
    let mut all = builds(cx);
    let entry = all.entry(main.clone()).or_insert_with(|| json!({}));
    let rerun = entry["pending"].as_bool() == Some(true);
    if let Some(o) = entry.as_object_mut() {
        o.remove("job");
        o.insert("pending".into(), json!(false));
        o.insert("state".into(), json!(state));
        o.insert("label".into(), json!(label));
        o.insert("errors".into(), json!(parsed.errors()));
        o.insert("warnings".into(), json!(parsed.warnings()));
        o.insert("ms".into(), json!(end.duration_ms));
        o.insert("from".into(), json!(from));
        o.insert("pdf".into(), json!(entry_has_pdf(o, state)));
        o.insert("last_job".into(), json!(end.id));
        match &notice {
            Some(n) => o.insert("notice".into(), n.clone()),
            None => o.remove("notice"),
        };
    }
    let by = entry["by"].as_str().unwrap_or("user").to_string();
    save_builds(cx, all);
    platform::invalidate(cx, "document");
    if rerun {
        let _ = build(cx, &main, &by);
    }
}

/// A PDF exists once a build succeeded (a failed one leaves the last).
fn entry_has_pdf(o: &Obj, state: &str) -> bool {
    state == "ok" || o.get("pdf").and_then(Value::as_bool) == Some(true)
}

/// Whether `main` was drawn recently: an agent's edit rebuilds only an
/// open document.
fn open_now(cx: &Context, main: &str) -> bool {
    builds(cx)
        .get(main)
        .and_then(|b| b["shown"].as_u64())
        .is_some_and(|t| host::now_ms().saturating_sub(t) < OPEN_MS)
}

fn document(cx: &Context, file: &str, narrow: bool) -> Value {
    let main = doc::main_for(file, &inputs(cx));
    let mut all = builds(cx);
    let now = host::now_ms();
    let first_time = !all.contains_key(&main);
    {
        let entry = all.entry(main.clone()).or_insert_with(|| json!({}));
        entry["shown"] = json!(now);
        entry["touched"] = json!(now);
    }
    save_builds(cx, all);
    let tool = platform::tool_state(cx, "typst");
    let installing = tool["installing"].as_bool() == Some(true);
    let missing = builds(cx)
        .get(&main)
        .is_some_and(|b| b["missing"].is_string());
    if first_time && setting_bool(cx, "build_on_open", true) {
        let _ = build(cx, &main, "user");
    } else if missing && !installing && !tool["installed"].is_null() {
        // Typst arrived (the Install button): build what waited for it.
        let _ = build(cx, &main, "user");
    }
    let b = builds(cx).get(&main).cloned().unwrap_or_else(|| json!({}));
    let busy = if b["job"].is_string() {
        Some("Building…".to_string())
    } else if installing {
        Some("Installing Typst…".to_string())
    } else {
        None
    };
    let layout = get(cx, "layouts")[file]
        .as_str()
        .unwrap_or("split")
        .to_string();
    let d = view::Doc {
        file,
        main: &main,
        layout: &layout,
        narrow,
        busy,
        state: b["state"].as_str().unwrap_or("new"),
        errors: b["errors"].as_u64().unwrap_or(0),
        warnings: b["warnings"].as_u64().unwrap_or(0),
        ms: b["ms"].as_u64(),
        from: b["from"].as_str(),
        has_pdf: b["pdf"].as_bool() == Some(true),
        log: b["last_job"]
            .as_str()
            .map(|j| format!("output:.jobs/{j}/stderr.log")),
        no_engine: b["missing"].is_string(),
        notice: b.get("notice").filter(|n| n.is_object()),
        key: doc::key(&main),
        pdf: doc::pdf(&main),
        beside: doc::beside(&main),
    };
    view::tree(&d)
}

/// The main file an agent names: a workspace-relative `.typ`.
fn agent_main(cx: &Context, args: &Value) -> Result<String, String> {
    let path = args["path"]
        .as_str()
        .ok_or("compile_typst needs `path`: the .typ file to build (workspace-relative)")?
        .trim()
        .trim_start_matches("./");
    if !path.ends_with(".typ") || path.starts_with('/') || path.split('/').any(|c| c == "..") {
        return Err(format!(
            "{path}: give a workspace-relative .typ file (the document, or one of its parts)"
        ));
    }
    host::stat(cx, path).map_err(|e| format!("{path}: {e}"))?;
    Ok(doc::main_for(path, &inputs(cx)))
}

/// The answer an agent reads once a build ended.
fn report(cx: &Context, main: &str, job: &str) -> ToolResult {
    let status = platform::job_status(cx, job);
    let parsed = diag::parse(&stderr_of(cx, job));
    let mut lines = Vec::new();
    let exit = status["exit"].as_i64();
    if status["timed_out"].as_bool() == Some(true) {
        lines.push(format!(
            "{main}: the build took longer than its time limit and was stopped."
        ));
    } else if exit == Some(0) {
        lines.push(format!(
            "{main} built: {} error(s), {} warning(s). The PDF is {} (the user sees it beside the source; Save PDF beside source copies it into the project).",
            parsed.errors(),
            parsed.warnings(),
            doc::pdf(main)
        ));
    } else {
        lines.push(format!(
            "{main} did not build: {} error(s), {} warning(s).",
            parsed.errors(),
            parsed.warnings()
        ));
    }
    for d in parsed.diags.iter().take(50) {
        lines.push(format!(
            "{}:{}:{}: {}: {}",
            d.file, d.line, d.column, d.severity, d.message
        ));
    }
    for g in parsed.general.iter().take(10) {
        lines.push(format!("error: {g}"));
    }
    if doc::too_old(&parsed.general) {
        lines.push("This host's typst is older than the plugin needs (0.13 or newer); the user can install the plugin's Typst from its card.".into());
    }
    let text = lines.join("\n");
    if exit == Some(0) {
        ToolResult::text(text)
    } else {
        ToolResult::error(text)
    }
}

const GUIDE: &str = "\
Writing reports in Typst here (the Typst plugin is on in this workspace):

- Typst is the recommended format for a new report: one small tool, fast builds,
  readable source. Use LaTeX only for a journal template or an existing project.
- Build with compile_typst {path}: it waits for the build and returns every error
  as file:line:col. Fix them and build again until it reports 0 errors. The user
  sees the PDF beside the source as it builds.
- Keep the report in one main .typ file; split long ones with #include \"ch/x.typ\".
  Figures: #image(\"figures/plot.png\", width: 80%) with paths relative to the file.
  Tables: #table(columns: 3, [a], [b], [c], ...). Math: $ E = m c^2 $.
- Headings = Title, == Section; lists with - and +; *bold*, _italic_, `code`.
- Set up once at the top: #set page(paper: \"a4\", numbering: \"1\"),
  #set text(size: 11pt), #set heading(numbering: \"1.1\").
- Packages from Typst Universe (#import \"@preview/name:version\") download on the
  first build and need the network.
- Never write the PDF into the project yourself: the build output stays in the
  plugin's folder; the user saves a copy beside the source when they want one.
";

impl Plugin for Typst {
    fn tools() -> Vec<ToolDef> {
        vec![
            ToolDef::new(
                "compile_typst",
                "Build a Typst document (a workspace-relative .typ file, or one of its parts) to PDF on this host and return its errors and warnings as file:line:col lines. Waits for the build (up to about 45 s); the user sees the PDF beside the source.",
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "The .typ file, workspace-relative"},
                }, "required": ["path"]}),
            ),
            ToolDef::new(
                "typst_guide",
                "How to write reports in Typst in this workspace: the build tool, figures, tables, math, packages.",
                json!({"type": "object", "properties": {}}),
            ),
        ]
    }

    fn instructions() -> Option<String> {
        Some("The Typst plugin is on here: build a .typ report with compile_typst {path} (it returns the errors to fix) and read typst_guide before writing one. Typst is the recommended format for new reports.".into())
    }

    fn call_tool(cx: Context, name: &str, args: Value) -> ToolResult {
        match name {
            "typst_guide" => ToolResult::text(GUIDE),
            "compile_typst" => {
                let main = match agent_main(&cx, &args) {
                    Ok(m) => m,
                    Err(e) => return ToolResult::error(e),
                };
                match build(&cx, &main, "agent") {
                    Ok(job) => ToolResult::wait(
                        job.clone(),
                        format!("{main} is still building (job {job}); call compile_typst again for the result."),
                    ),
                    Err(err) if doc::not_found(&err) => ToolResult::error(format!(
                        "No typst on this host ({err}). Ask the user to install Typst from the Typst plugin's card (one click), or to load their own in Environment settings."
                    )),
                    Err(err) => ToolResult::error(err),
                }
            }
            other => ToolResult::error(format!("unknown tool {other}")),
        }
    }

    fn tool_resume(cx: Context, _name: &str, job: &str) -> ToolResult {
        let main = get(&cx, "jobs")[job]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| "the document".into());
        report(&cx, &main, job)
    }

    fn render(cx: Context, view: &str, args: Value) -> Result<Value, String> {
        if view != "document" {
            return Err(format!("no view {view}"));
        }
        let file = args["file"]
            .as_str()
            .ok_or("the Typst view opens a .typ file")?;
        Ok(document(
            &cx,
            file,
            args["width"].as_str() == Some("narrow"),
        ))
    }

    fn on_action(
        cx: Context,
        view: &str,
        action: &str,
        payload: Value,
    ) -> Result<Option<Value>, String> {
        if action == "layout" {
            let file = payload["file"].as_str().ok_or("which file?")?;
            let mode = match payload["value"].as_str() {
                Some(m @ ("split" | "source" | "pdf")) => m,
                _ => return Err("a layout is split, source or pdf".into()),
            };
            let mut layouts = get(&cx, "layouts").as_object().cloned().unwrap_or_default();
            layouts.insert(file.to_string(), json!(mode));
            while layouts.len() > 64 {
                let first = layouts.keys().next().cloned();
                if let Some(k) = first {
                    layouts.remove(&k);
                }
            }
            put(&cx, "layouts", &Value::Object(layouts));
            return Ok(Some(document(&cx, file, false)));
        }
        match action {
            "build" => {
                let main = payload["main"].as_str().ok_or("which document?")?;
                match build(&cx, main, "user") {
                    Ok(_) => Ok(None),
                    Err(err) if doc::not_found(&err) => Ok(None),
                    Err(err) => Err(err),
                }
            }
            other => Err(format!("{view} has no action {other}")),
        }
    }

    fn on_event(cx: Context, event: Event) -> Option<String> {
        match event {
            Event::FileSaved(path) => {
                let main = doc::main_for(&path, &inputs(&cx));
                if setting_bool(&cx, "build_on_save", true) && main.ends_with(".typ") {
                    let _ = build(&cx, &main, "user");
                }
            }
            Event::FileChanged(path) => {
                let main = doc::main_for(&path, &inputs(&cx));
                if main.ends_with(".typ")
                    && setting_bool(&cx, "build_on_agent_edit", true)
                    && open_now(&cx, &main)
                {
                    let _ = build(&cx, &main, "agent");
                }
            }
            Event::JobFinished(end) => finish(&cx, &end),
            Event::SettingsChanged(_) => platform::invalidate(&cx, "document"),
            _ => {}
        }
        None
    }
}

chimaera_plugin_api::export!(Typst);
