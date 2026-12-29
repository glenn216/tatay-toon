use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

mod brightness;
mod frame_check;
mod plan_check;

#[cfg(unix)]
use std::os::unix::process::CommandExt;

const MAX_OUTPUT: usize = 200_000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_RETAINED_JOBS: usize = 100;

struct App {
    root: PathBuf,
    board_builds: HashMap<String, String>,
    board_approvals: HashMap<String, String>,
    preview_approvals: HashMap<String, String>,
    jobs: HashMap<String, Job>,
    next_job_id: u64,
    active_renders: Arc<Mutex<HashSet<String>>>,
}

#[derive(Clone)]
struct CommandResult {
    code: i32,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

#[derive(Clone)]
struct Job {
    film: String,
    chapter: u64,
    preview: bool,
    child: Arc<Mutex<Child>>,
    state: Arc<Mutex<JobState>>,
}

struct JobState {
    status: String,
    approved: bool,
    result: Option<CommandResult>,
}

fn main() {
    let command = env::args().nth(1);
    if command.as_deref() == Some("plan-check") {
        let path = env::args().nth(2).unwrap_or_else(|| "SHOT-PLAN.md".into());
        std::process::exit(plan_check::run(&path));
    }
    if command.as_deref() == Some("brightness") {
        let path = env::args()
            .nth(2)
            .unwrap_or_else(|| "render/ch01-picture.mp4".into());
        std::process::exit(brightness::run(&path));
    }
    if command.as_deref() == Some("frame-check") {
        std::process::exit(frame_check::run(&env::args().skip(2).collect::<Vec<_>>()));
    }

    let root = match repository_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };

    let mut app = App {
        root,
        board_builds: HashMap::new(),
        board_approvals: HashMap::new(),
        preview_approvals: HashMap::new(),
        jobs: HashMap::new(),
        next_job_id: 1,
        active_renders: Arc::new(Mutex::new(HashSet::new())),
    };

    if command.as_deref() == Some("mcp") {
        if let Err(error) = serve_mcp(&mut app) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    } else {
        eprintln!(
            "usage: tatay-control mcp | plan-check <path> | brightness <video> | frame-check <chapter>"
        );
        std::process::exit(2);
    }
}

fn repository_root() -> Result<PathBuf, String> {
    if let Some(value) = env::var_os("TATAY_ROOT") {
        return canonicalize_root(PathBuf::from(value));
    }

    let mut current = env::current_dir().map_err(|error| error.to_string())?;
    loop {
        if current.join("tools").is_dir() && current.join("engine").is_dir() {
            return Ok(current);
        }
        if !current.pop() {
            return Err("could not find tatay-toon root; set TATAY_ROOT".into());
        }
    }
}

fn canonicalize_root(path: PathBuf) -> Result<PathBuf, String> {
    let root = fs::canonicalize(path).map_err(|error| error.to_string())?;
    if !root.join("tools").is_dir() || !root.join("engine").is_dir() {
        return Err("TATAY_ROOT is not a tatay-toon repository".into());
    }
    Ok(root)
}

fn serve_mcp(app: &mut App) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::BufWriter::new(io::stdout());

    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value =
            serde_json::from_str(&line).map_err(|error| format!("invalid JSON-RPC: {error}"))?;
        let response = handle_request(app, &request);
        if let Some(response) = response {
            serde_json::to_writer(&mut stdout, &response).map_err(|error| error.to_string())?;
            stdout.write_all(b"\n").map_err(|error| error.to_string())?;
            stdout.flush().map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn handle_request(app: &mut App, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");

    match method {
        "notifications/initialized" | "notifications/cancelled" => None,
        "initialize" => Some(json_rpc_result(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "tatay-control", "version": "0.1.0" }
            }),
        )),
        "tools/list" => Some(json_rpc_result(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => Some(json_rpc_result(id, call_tool(app, request))),
        _ => Some(json_rpc_error(id, -32601, "method not found")),
    }
}

fn json_rpc_result(id: Option<Value>, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn json_rpc_error(id: Option<Value>, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "preflight",
            "description": "Validate a film shot plan and chapter lint before rendering.",
            "inputSchema": {
                "type": "object",
                "required": ["film", "chapter"],
                "properties": {
                    "film": { "type": "string" },
                    "chapter": { "type": "integer", "minimum": 1 }
                }
            }
        },
        {
            "name": "build_board",
            "description": "Build the storyboard board and record its source fingerprint.",
            "inputSchema": {
                "type": "object",
                "required": ["film"],
                "properties": { "film": { "type": "string" } }
            }
        },
        {
            "name": "approve_board",
            "description": "Approve the most recent board only if its source files are unchanged.",
            "inputSchema": {
                "type": "object",
                "required": ["film"],
                "properties": { "film": { "type": "string" } }
            }
        },
        {
            "name": "render_preview",
            "description": "Render a preview after board approval.",
            "inputSchema": {
                "type": "object",
                "required": ["film", "chapter"],
                "properties": {
                    "film": { "type": "string" },
                    "chapter": { "type": "integer", "minimum": 1 }
                }
            }
        },
        {
            "name": "start_render",
            "description": "Start a preview or full render without blocking the MCP session.",
            "inputSchema": {
                "type": "object",
                "required": ["film", "chapter"],
                "properties": {
                    "film": { "type": "string" },
                    "chapter": { "type": "integer", "minimum": 1 },
                    "preview": { "type": "boolean", "default": true },
                    "confirm": { "type": "boolean" }
                }
            }
        },
        {
            "name": "get_render_status",
            "description": "Get the status of an asynchronous render.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": { "job_id": { "type": "string" } }
            }
        },
        {
            "name": "cancel_render",
            "description": "Cancel a running asynchronous render.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": { "job_id": { "type": "string" } }
            }
        },
        {
            "name": "approve_preview",
            "description": "Approve a completed passing preview job so a full render can be requested.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "job_id": { "type": "string" }
                }
            }
        },
        {
            "name": "render_full",
            "description": "Render full size after board and preview approval.",
            "inputSchema": {
                "type": "object",
                "required": ["film", "chapter", "confirm"],
                "properties": {
                    "film": { "type": "string" },
                    "chapter": { "type": "integer", "minimum": 1 },
                    "confirm": { "type": "boolean" }
                }
            }
        }
    ])
}

fn call_tool(app: &mut App, request: &Value) -> Value {
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match name {
        "preflight" => tool_preflight(app, &args),
        "build_board" => tool_build_board(app, &args),
        "approve_board" => tool_approve_board(app, &args),
        "render_preview" => tool_start_render(app, &args),
        "start_render" => tool_start_render(app, &args),
        "get_render_status" => tool_get_render_status(app, &args),
        "cancel_render" => tool_cancel_render(app, &args),
        "approve_preview" => tool_approve_preview(app, &args),
        "render_full" => tool_render(app, &args),
        _ => tool_error(format!("unknown tool: {name}")),
    }
}

fn tool_preflight(app: &App, args: &Value) -> Value {
    let film = match film_arg(app, args) {
        Ok(film) => film,
        Err(error) => return tool_error(error),
    };
    let chapter = match chapter_arg(args) {
        Ok(chapter) => chapter,
        Err(error) => return tool_error(error),
    };

    let plan = run_python(
        app,
        &[
            "film/plan_check.py",
            &format!("projects/{film}/SHOT-PLAN.md"),
        ],
        &app.root,
    );
    let lint = run_command(
        Path::new("node"),
        &[
            app.root.join("tools/film/chinfo.mjs"),
            chapter.to_string().into(),
            "--lint".into(),
            "--captions".into(),
        ],
        &app.root.join("projects").join(&film),
    );

    let lint_ok = lint.code == 0
        && serde_json::from_str::<Value>(&lint.stdout)
            .ok()
            .and_then(|value| {
                value["lint"]["errors"]
                    .as_array()
                    .map(|items| items.is_empty())
            })
            .unwrap_or(false);
    let mut lint_json = command_json(&lint);
    lint_json["ok"] = Value::Bool(lint_ok);
    tool_json(json!({
        "film": film,
        "chapter": chapter,
        "passed": plan.code == 0 && lint_ok,
        "checks": {
            "shot_plan": command_json(&plan),
            "chapter_lint": lint_json
        }
    }))
}

fn tool_build_board(app: &mut App, args: &Value) -> Value {
    let film = match film_arg(app, args) {
        Ok(film) => film,
        Err(error) => return tool_error(error),
    };
    invalidate_board_state(app, &film);
    let result = run_python(
        app,
        &["film/board.py", &format!("projects/{film}")],
        &app.root,
    );
    if result.code == 0 {
        match source_fingerprint(app, &film) {
            Ok(fingerprint) => {
                app.board_builds.insert(film.clone(), fingerprint);
            }
            Err(error) => return tool_error(error),
        }
    }
    tool_json(command_json(&result))
}

fn invalidate_board_state(app: &mut App, film: &str) {
    app.board_builds.remove(film);
    app.board_approvals.remove(film);
    app.preview_approvals
        .retain(|key, _| !key.starts_with(&format!("{film}:")));
}

fn tool_approve_board(app: &mut App, args: &Value) -> Value {
    let film = match film_arg(app, args) {
        Ok(film) => film,
        Err(error) => return tool_error(error),
    };
    let current = match source_fingerprint(app, &film) {
        Ok(value) => value,
        Err(error) => return tool_error(error),
    };
    if app.board_builds.get(&film) != Some(&current) {
        return tool_error("build_board must pass again after source changes".into());
    }
    app.board_approvals.insert(film.clone(), current);
    tool_json(json!({ "film": film, "approved": true }))
}

fn tool_render(app: &mut App, args: &Value) -> Value {
    let (film, chapter) = match validate_render_request(app, args, false) {
        Ok(value) => value,
        Err(error) => return tool_error(error),
    };

    let key = render_key(&film, chapter);
    if !claim_render(&app.active_renders, &key) {
        return tool_error(format!("a render is already running for {key}"));
    }
    let command_args = render_command_args(app, &film, chapter, false);
    let result = run_command(Path::new("bash"), &command_args, &app.root);
    release_render(&app.active_renders, &key);
    tool_json(command_json(&result))
}

fn validate_render_request(
    app: &App,
    args: &Value,
    preview: bool,
) -> Result<(String, u64), String> {
    let film = film_arg(app, args)?;
    let chapter = chapter_arg(args)?;
    if app.board_approvals.get(&film) != source_fingerprint(app, &film).ok().as_ref() {
        return Err("board approval is missing or stale".into());
    }
    if !preview {
        let key = format!("{film}:{chapter}");
        if args.get("confirm").and_then(Value::as_bool) != Some(true) {
            return Err("full rendering requires confirm: true".into());
        }
        let preview_key = current_preview_key(app, &film, chapter)?;
        if app.preview_approvals.get(&key) != Some(&preview_key) {
            return Err("a passing preview approval is required".into());
        }
    }
    Ok((film, chapter))
}

fn render_command_args(app: &App, film: &str, chapter: u64, preview: bool) -> Vec<PathBuf> {
    let mut args = vec![
        app.root.join("tools/film/render_ch.sh"),
        PathBuf::from(format!("projects/{film}")),
        chapter.to_string().into(),
    ];
    if preview {
        args.push("--preview".into());
    }
    args
}

fn render_key(film: &str, chapter: u64) -> String {
    format!("{film}:{chapter}")
}

fn claim_render(active_renders: &Arc<Mutex<HashSet<String>>>, key: &str) -> bool {
    let mut active = active_renders.lock().expect("render lock poisoned");
    active.insert(key.to_string())
}

fn release_render(active_renders: &Arc<Mutex<HashSet<String>>>, key: &str) {
    active_renders
        .lock()
        .expect("render lock poisoned")
        .remove(key);
}

fn tool_start_render(app: &mut App, args: &Value) -> Value {
    let preview = args.get("preview").and_then(Value::as_bool).unwrap_or(true);
    let (film, chapter) = match validate_render_request(app, args, preview) {
        Ok(value) => value,
        Err(error) => return tool_error(error),
    };
    let key = render_key(&film, chapter);
    if !claim_render(&app.active_renders, &key) {
        return tool_error(format!("a render is already running for {key}"));
    }
    if preview {
        if let Err(error) = clear_preview_artifacts(app, &film, chapter) {
            release_render(&app.active_renders, &key);
            return tool_error(error);
        }
    }
    let command_args = render_command_args(app, &film, chapter, preview);
    let (child, stdout, stderr) = match spawn_command(Path::new("bash"), &command_args, &app.root) {
        Ok(value) => value,
        Err(error) => {
            release_render(&app.active_renders, &key);
            return tool_json(command_json(&error));
        }
    };
    let child = Arc::new(Mutex::new(child));
    let state = Arc::new(Mutex::new(JobState {
        status: "running".into(),
        approved: false,
        result: None,
    }));
    let id = format!("render-{}", app.next_job_id);
    app.next_job_id += 1;
    prune_jobs(app);
    let job = Job {
        film: film.clone(),
        chapter,
        preview,
        child: Arc::clone(&child),
        state: Arc::clone(&state),
    };
    app.jobs.insert(id.clone(), job);
    let active_renders = Arc::clone(&app.active_renders);
    thread::spawn(move || {
        let result = collect_shared_child_output(child, stdout, stderr);
        let mut state = state.lock().expect("job state lock poisoned");
        if state.status != "cancelled" {
            state.status = if result.code == 0 && !result.timed_out {
                "completed".into()
            } else {
                "failed".into()
            };
        }
        state.result = Some(result);
        release_render(&active_renders, &key);
    });
    tool_json(
        json!({ "id": id, "status": "running", "film": film, "chapter": chapter, "preview": preview }),
    )
}

fn prune_jobs(app: &mut App) {
    while app.jobs.len() >= MAX_RETAINED_JOBS {
        let removable = app.jobs.iter().find_map(|(id, job)| {
            let state = job.state.lock().expect("job state lock poisoned");
            (state.status != "running").then(|| id.clone())
        });
        match removable {
            Some(id) => {
                app.jobs.remove(&id);
            }
            None => break,
        }
    }
}

fn tool_get_render_status(app: &App, args: &Value) -> Value {
    let id = match args.get("job_id").and_then(Value::as_str) {
        Some(id) => id,
        None => return tool_error("job_id is required".into()),
    };
    let job = match app.jobs.get(id) {
        Some(job) => job,
        None => return tool_error(format!("render job does not exist: {id}")),
    };
    tool_json(job_json(id, job))
}

fn tool_cancel_render(app: &App, args: &Value) -> Value {
    let id = match args.get("job_id").and_then(Value::as_str) {
        Some(id) => id,
        None => return tool_error("job_id is required".into()),
    };
    let job = match app.jobs.get(id) {
        Some(job) => job,
        None => return tool_error(format!("render job does not exist: {id}")),
    };
    let mut state = job.state.lock().expect("job state lock poisoned");
    if state.status == "running" {
        kill_process_tree(&mut job.child.lock().expect("child lock poisoned"));
        state.status = "cancelled".into();
    }
    tool_json(job_json_locked(id, job, &state))
}

fn job_json(id: &str, job: &Job) -> Value {
    let state = job.state.lock().expect("job state lock poisoned");
    job_json_locked(id, job, &state)
}

fn job_json_locked(id: &str, job: &Job, state: &JobState) -> Value {
    let mut result = json!({
        "id": id,
        "status": state.status,
        "film": job.film,
        "chapter": job.chapter,
        "preview": job.preview,
        "approved": state.approved
    });
    if let Some(command) = &state.result {
        result["result"] = command_json(command);
    }
    result
}

fn tool_approve_preview(app: &mut App, args: &Value) -> Value {
    let id = match args.get("job_id").and_then(Value::as_str) {
        Some(id) => id,
        None => return tool_error("job_id is required".into()),
    };
    let job = match app.jobs.get(id) {
        Some(job) => job.clone(),
        None => return tool_error(format!("render job does not exist: {id}")),
    };
    let mut state = job.state.lock().expect("job state lock poisoned");
    if !job.preview
        || state.status != "completed"
        || state.result.as_ref().map(|r| r.code) != Some(0)
    {
        return tool_error("only a completed passing preview job can be approved".into());
    }
    let preview_key = match current_preview_key(app, &job.film, job.chapter) {
        Ok(key) => key,
        Err(error) => return tool_error(error),
    };
    state.approved = true;
    drop(state);
    app.preview_approvals
        .insert(format!("{}:{}", job.film, job.chapter), preview_key);
    tool_json(job_json(id, &job))
}

fn clear_preview_artifacts(app: &App, film: &str, chapter: u64) -> Result<(), String> {
    let root = app.root.join("projects").join(film).join("render/preview");
    let nn = format!("{chapter:02}");
    for path in [
        root.join(format!("ch{nn}-picture.mp4")),
        root.join(format!("ch{nn}-info.json")),
    ] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("could not clear preview artifact: {error}")),
        }
    }
    Ok(())
}

fn current_preview_key(app: &App, film: &str, chapter: u64) -> Result<String, String> {
    let root = app.root.join("projects").join(film).join("render/preview");
    let nn = format!("{chapter:02}");
    let paths = [
        root.join(format!("ch{nn}-picture.mp4")),
        root.join(format!("ch{nn}-info.json")),
    ];
    let mut hasher = Sha256::new();
    for path in paths {
        let bytes = fs::read(&path)
            .map_err(|error| format!("preview artifact is missing or unreadable: {error}"))?;
        hasher.update(bytes);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn source_fingerprint(app: &App, film: &str) -> Result<String, String> {
    let root = film_path(app, film)?;
    let mut files = Vec::new();
    collect_files(&root, &mut files)?;
    files.retain(|path| {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        let relative = path.strip_prefix(&root).unwrap_or(path);
        let in_tree = relative.starts_with("chapters")
            || relative.starts_with("sets")
            || relative.starts_with("web");
        in_tree && path.extension().and_then(|value| value.to_str()) == Some("js")
            || matches!(name, "SHOT-PLAN.md" | "film.json")
            || name.ends_with("_cast.js")
            || name.ends_with("_ext.js")
    });
    files.sort();
    let mut hasher = Sha256::new();
    for path in files {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(fs::read(&path).map_err(|error| error.to_string())?);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn collect_files(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

fn film_arg(app: &App, args: &Value) -> Result<String, String> {
    let film = args
        .get("film")
        .and_then(Value::as_str)
        .ok_or_else(|| "film is required".to_string())?;
    if !is_valid_slug(film) {
        return Err("film must be a lowercase slug such as my-film".into());
    }
    film_path(app, film).map(|_| film.to_string())
}

fn is_valid_slug(film: &str) -> bool {
    !film.is_empty()
        && film.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
        && !film.starts_with('-')
        && !film.ends_with('-')
        && !film.contains("--")
}

fn chapter_arg(args: &Value) -> Result<u64, String> {
    let chapter = args
        .get("chapter")
        .and_then(Value::as_u64)
        .ok_or_else(|| "chapter must be a positive integer".to_string())?;
    if chapter == 0 {
        Err("chapter must be a positive integer".into())
    } else {
        Ok(chapter)
    }
}

fn film_path(app: &App, film: &str) -> Result<PathBuf, String> {
    let projects =
        fs::canonicalize(app.root.join("projects")).map_err(|error| error.to_string())?;
    let path = fs::canonicalize(projects.join(film)).map_err(|error| error.to_string())?;
    if !path.starts_with(&projects) || !path.is_dir() {
        return Err("film path is outside projects".into());
    }
    Ok(path)
}

fn run_python(app: &App, args: &[&str], cwd: &Path) -> CommandResult {
    let python = if app.root.join(".venv/Scripts/python.exe").is_file() {
        app.root.join(".venv/Scripts/python.exe")
    } else if app.root.join(".venv/bin/python").is_file() {
        app.root.join(".venv/bin/python")
    } else if cfg!(windows) {
        PathBuf::from("py")
    } else {
        PathBuf::from("python3")
    };
    let mut command_args = vec![app.root.join("tools")];
    let script = app.root.join("tools").join(args[0]);
    command_args[0] = script;
    for arg in &args[1..] {
        command_args.push((*arg).into());
    }
    run_command(&python, &command_args, cwd)
}

fn run_command(program: &Path, args: &[PathBuf], cwd: &Path) -> CommandResult {
    let (child, stdout, stderr) = match spawn_command(program, args, cwd) {
        Ok(value) => value,
        Err(error) => return error,
    };
    collect_child_output(child, stdout, stderr)
}

fn spawn_command(
    program: &Path,
    args: &[PathBuf],
    cwd: &Path,
) -> Result<(Child, ChildStdout, ChildStderr), CommandResult> {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd);
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            if libc::setpgid(0, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Err(CommandResult {
                code: -1,
                stdout: String::new(),
                stderr: error.to_string(),
                timed_out: false,
            });
        }
    };
    let stdout = child.stdout.take().expect("stdout pipe configured");
    let stderr = child.stderr.take().expect("stderr pipe configured");
    Ok((child, stdout, stderr))
}

fn read_capped(mut reader: impl Read) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        output.extend_from_slice(&buffer[..count]);
        if output.len() > MAX_OUTPUT {
            let keep_from = output.len() - MAX_OUTPUT;
            output.drain(..keep_from);
        }
    }
    output
}

fn output_threads(
    stdout: ChildStdout,
    stderr: ChildStderr,
) -> (thread::JoinHandle<Vec<u8>>, thread::JoinHandle<Vec<u8>>) {
    let stdout_thread = thread::spawn(move || read_capped(stdout));
    let stderr_thread = thread::spawn(move || read_capped(stderr));
    (stdout_thread, stderr_thread)
}

fn collect_child_output(
    mut child: Child,
    stdout: ChildStdout,
    stderr: ChildStderr,
) -> CommandResult {
    let (stdout_thread, stderr_thread) = output_threads(stdout, stderr);
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_thread.join().unwrap_or_default();
                let stderr = stderr_thread.join().unwrap_or_default();
                return CommandResult {
                    code: status.code().unwrap_or(-1),
                    stdout: capped(&stdout),
                    stderr: capped(&stderr),
                    timed_out: false,
                };
            }
            Ok(None) if started.elapsed() < COMMAND_TIMEOUT => {
                thread::sleep(Duration::from_millis(100))
            }
            Ok(None) => {
                kill_process_tree(&mut child);
                let stdout = stdout_thread.join().unwrap_or_default();
                let stderr = stderr_thread.join().unwrap_or_default();
                return CommandResult {
                    code: -1,
                    stdout: capped(&stdout),
                    stderr: format!("{}\ncommand timed out", capped(&stderr))
                        .trim()
                        .into(),
                    timed_out: true,
                };
            }
            Err(error) => {
                kill_process_tree(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return CommandResult {
                    code: -1,
                    stdout: String::new(),
                    stderr: error.to_string(),
                    timed_out: false,
                };
            }
        }
    }
}

fn collect_shared_child_output(
    child: Arc<Mutex<Child>>,
    stdout: ChildStdout,
    stderr: ChildStderr,
) -> CommandResult {
    let (stdout_thread, stderr_thread) = output_threads(stdout, stderr);
    let started = Instant::now();
    loop {
        let status = child.lock().expect("child lock poisoned").try_wait();
        match status {
            Ok(Some(status)) => {
                let stdout = stdout_thread.join().unwrap_or_default();
                let stderr = stderr_thread.join().unwrap_or_default();
                return CommandResult {
                    code: status.code().unwrap_or(-1),
                    stdout: capped(&stdout),
                    stderr: capped(&stderr),
                    timed_out: false,
                };
            }
            Ok(None) if started.elapsed() < COMMAND_TIMEOUT => {
                thread::sleep(Duration::from_millis(100))
            }
            Ok(None) => {
                kill_process_tree(&mut child.lock().expect("child lock poisoned"));
                let stdout = stdout_thread.join().unwrap_or_default();
                let stderr = stderr_thread.join().unwrap_or_default();
                return CommandResult {
                    code: -1,
                    stdout: capped(&stdout),
                    stderr: format!("{}\ncommand timed out", capped(&stderr))
                        .trim()
                        .into(),
                    timed_out: true,
                };
            }
            Err(error) => {
                kill_process_tree(&mut child.lock().expect("child lock poisoned"));
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return CommandResult {
                    code: -1,
                    stdout: String::new(),
                    stderr: error.to_string(),
                    timed_out: false,
                };
            }
        }
    }
}

fn kill_process_tree(child: &mut Child) {
    if cfg!(windows) {
        let pid = child.id();
        let _ = Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/t", "/f"])
            .status();
    } else {
        #[cfg(unix)]
        unsafe {
            let _ = libc::kill(-(child.id() as i32), libc::SIGTERM);
        }
        #[cfg(not(unix))]
        let _ = child.kill();
    }
}

fn capped(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.len() > MAX_OUTPUT {
        text[text.len() - MAX_OUTPUT..].to_string()
    } else {
        text.into_owned()
    }
}

fn command_json(result: &CommandResult) -> Value {
    json!({
        "ok": result.code == 0 && !result.timed_out,
        "exitCode": result.code,
        "timedOut": result.timed_out,
        "stdout": result.stdout.trim(),
        "stderr": result.stderr.trim()
    })
}

fn tool_json(value: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }] })
}

fn tool_error(message: String) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

#[cfg(test)]
mod tests {
    use super::{
        claim_render, invalidate_board_state, is_valid_slug, prune_jobs, read_capped, render_key,
        App, Job, JobState, MAX_RETAINED_JOBS,
    };
    use std::{
        collections::{HashMap, HashSet},
        fs,
        io::Cursor,
        path::PathBuf,
        process::Command,
        sync::{Arc, Mutex},
    };

    #[test]
    fn accepts_safe_film_slugs() {
        assert!(is_valid_slug("my-film-2"));
    }

    #[test]
    fn rejects_path_traversal_and_ambiguous_slugs() {
        assert!(!is_valid_slug("../film"));
        assert!(!is_valid_slug("film/one"));
        assert!(!is_valid_slug("two--words"));
    }

    #[test]
    fn caps_subprocess_output_while_reading() {
        let output = read_capped(Cursor::new(vec![b'x'; super::MAX_OUTPUT + 10]));
        assert_eq!(output.len(), super::MAX_OUTPUT);
    }

    #[test]
    fn preview_key_requires_both_artifacts() {
        let root =
            std::env::temp_dir().join(format!("tatay-control-preview-{}", std::process::id()));
        let preview = root.join("projects/film/render/preview");
        fs::create_dir_all(&preview).expect("preview directory");
        fs::write(preview.join("ch01-picture.mp4"), b"video").expect("video artifact");
        let app = App {
            root: root.clone(),
            board_builds: HashMap::new(),
            board_approvals: HashMap::new(),
            preview_approvals: HashMap::new(),
            jobs: HashMap::new(),
            next_job_id: 1,
            active_renders: Arc::new(Mutex::new(HashSet::new())),
        };
        assert!(super::current_preview_key(&app, "film", 1).is_err());
        fs::remove_dir_all(root).expect("remove preview fixture");
    }

    #[test]
    fn failed_board_rebuild_clears_previous_approval_state() {
        let mut app = App {
            root: PathBuf::new(),
            board_builds: HashMap::from([("film".into(), "fingerprint".into())]),
            board_approvals: HashMap::from([("film".into(), "fingerprint".into())]),
            preview_approvals: HashMap::from([("film:1".into(), "preview".into())]),
            jobs: HashMap::new(),
            next_job_id: 1,
            active_renders: Arc::new(Mutex::new(HashSet::new())),
        };
        invalidate_board_state(&mut app, "film");
        assert!(app.board_builds.is_empty());
        assert!(app.board_approvals.is_empty());
        assert!(app.preview_approvals.is_empty());
    }

    #[test]
    fn duplicate_render_keys_are_rejected_until_released() {
        let active = Arc::new(Mutex::new(HashSet::new()));
        let key = render_key("film", 1);
        assert!(claim_render(&active, &key));
        assert!(!claim_render(&active, &key));
        super::release_render(&active, &key);
        assert!(claim_render(&active, &key));
    }

    #[test]
    fn completed_jobs_are_pruned_at_the_retention_limit() {
        let active_renders = Arc::new(Mutex::new(HashSet::new()));
        let mut jobs = HashMap::new();
        for index in 0..MAX_RETAINED_JOBS {
            let mut child = Command::new(if cfg!(windows) { "cmd" } else { "sh" })
                .args(if cfg!(windows) {
                    &["/C", "exit 0"][..]
                } else {
                    &["-c", "exit 0"][..]
                })
                .spawn()
                .expect("test child");
            let _ = child.wait();
            jobs.insert(
                format!("render-{index}"),
                Job {
                    film: "film".into(),
                    chapter: 1,
                    preview: true,
                    child: Arc::new(Mutex::new(child)),
                    state: Arc::new(Mutex::new(JobState {
                        status: "completed".into(),
                        approved: false,
                        result: None,
                    })),
                },
            );
        }
        let mut app = App {
            root: PathBuf::new(),
            board_builds: HashMap::new(),
            board_approvals: HashMap::new(),
            preview_approvals: HashMap::new(),
            jobs,
            next_job_id: MAX_RETAINED_JOBS as u64 + 1,
            active_renders,
        };
        prune_jobs(&mut app);
        assert!(app.jobs.len() < MAX_RETAINED_JOBS);
    }
}
