import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { CallToolRequestSchema, ListToolsRequestSchema } from "@modelcontextprotocol/sdk/types.js";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const PROJECTS = join(ROOT, "projects");
const TOOLS = join(ROOT, "tools");
const PYTHON = process.env.PYTHON ||
  (existsSync(join(ROOT, ".venv", "Scripts", "python.exe")) ? join(ROOT, ".venv", "Scripts", "python.exe") :
   existsSync(join(ROOT, ".venv", "bin", "python")) ? join(ROOT, ".venv", "bin", "python") :
   process.platform === "win32" ? "py" : "python3");
const jobs = new Map();
const activeRenders = new Map();
const boardApprovals = new Map();
const boardBuilds = new Map();
const MAX_OUTPUT = 200000;
const JOB_RETENTION_MS = 60 * 60 * 1000;
let nextJobId = 1;

const text = (value) => ({ content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value, null, 2) }] });
const failure = (message) => ({ content: [{ type: "text", text: message }], isError: true });

function filmPath(slug, mustExist = true) {
  if (typeof slug !== "string" || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(slug)) {
    throw new Error("film must be a lowercase slug such as my-film");
  }
  const path = resolve(PROJECTS, slug);
  const rel = relative(PROJECTS, path);
  if (rel.startsWith("..") || rel.includes(":")) throw new Error("film path is outside projects");
  if (mustExist && (!existsSync(path) || !statSync(path).isDirectory())) {
    throw new Error(`film does not exist: ${slug}`);
  }
  if (!mustExist) return path;
  const actual = realpathSync(path);
  const actualRel = relative(realpathSync(PROJECTS), actual);
  if (actualRel.startsWith("..") || actualRel.includes(":")) throw new Error("film symlink points outside projects");
  return actual;
}

function run(command, args, { cwd = ROOT, timeoutMs = 30 * 60 * 1000 } = {}) {
  return new Promise((resolveRun) => {
    const child = spawn(command, args, { cwd, shell: false, windowsHide: true, detached: process.platform !== "win32" });
    const output = { stdout: "", stderr: "" };
    let timedOut = false;
    child.stdout.on("data", (chunk) => { appendOutput(output, "stdout", chunk); });
    child.stderr.on("data", (chunk) => { appendOutput(output, "stderr", chunk); });
    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(child);
    }, timeoutMs);
    child.on("error", (error) => {
      clearTimeout(timer);
      appendOutput(output, "stderr", error.message);
      resolveRun({ code: -1, ...output, timedOut });
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      resolveRun({ code: code ?? -1, ...output, timedOut });
    });
  });
}

function appendOutput(job, field, chunk) {
  const value = `${job[field]}${chunk}`;
  job[field] = value.length > MAX_OUTPUT ? value.slice(-MAX_OUTPUT) : value;
}

function renderKey(film, chapter) {
  return `${film}:${chapter}`;
}

function claimRender(key) {
  if (activeRenders.has(key)) throw new Error(`a render is already running for ${key}`);
  activeRenders.set(key, true);
}

function releaseRender(key) {
  activeRenders.delete(key);
}

function boardFingerprint(film) {
  const root = filmPath(film);
  const files = [];
  const addTree = (dir, filter) => {
    if (!existsSync(dir)) return;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) addTree(path, filter);
      else if (filter(path)) files.push(path);
    }
  };
  addTree(root, (path) => /(?:SHOT-PLAN\.md|film\.json|_cast\.js$|_ext\.js$)$/.test(path));
  addTree(join(root, "chapters"), (path) => /\.js$/.test(path));
  addTree(join(root, "sets"), (path) => /\.js$/.test(path));
  addTree(join(root, "web"), (path) => /\.js$/.test(path));
  files.sort();
  const hash = createHash("sha256");
  for (const file of files) {
    hash.update(file);
    hash.update(existsSync(file) ? readFileSync(file) : "<missing>");
  }
  return hash.digest("hex");
}

function hasBoardApproval(film) {
  return boardApprovals.get(film) === boardFingerprint(film);
}

function killProcessTree(child) {
  if (!child.pid) return;
  if (process.platform === "win32") {
    spawn("taskkill", ["/pid", String(child.pid), "/t", "/f"], { windowsHide: true });
  } else {
    try { process.kill(-child.pid, "SIGTERM"); } catch { child.kill("SIGTERM"); }
  }
}

async function runRender(args, key) {
  claimRender(key);
  try {
    return await bash("film/render_ch.sh", args);
  } finally {
    releaseRender(key);
  }
}

function startJob(command, args, { cwd = ROOT, key, film, chapter, preview } = {}) {
  claimRender(key);
  const id = `render-${nextJobId++}`;
  const child = spawn(command, args, { cwd, shell: false, windowsHide: true, detached: process.platform !== "win32" });
  const job = { id, status: "running", command, args, film, chapter, preview, key, startedAt: new Date().toISOString(), stdout: "", stderr: "", child };
  jobs.set(id, job);
  child.stdout.on("data", (chunk) => { appendOutput(job, "stdout", chunk); });
  child.stderr.on("data", (chunk) => { appendOutput(job, "stderr", chunk); });
  child.on("error", (error) => {
    job.status = "failed";
    appendOutput(job, "stderr", error.message);
    job.exitCode = -1;
    job.finishedAt = new Date().toISOString();
    releaseRender(job.key);
    delete job.child;
  });
  child.on("close", (code) => {
    if (job.status === "running") job.status = code === 0 ? "completed" : "failed";
    job.exitCode = code ?? -1;
    job.finishedAt = new Date().toISOString();
    releaseRender(job.key);
    delete job.child;
    setTimeout(() => { if (jobs.get(id) === job) jobs.delete(id); }, JOB_RETENTION_MS).unref();
  });
  return id;
}

function jobResult(job) {
  return {
    id: job.id,
    status: job.status,
    startedAt: job.startedAt,
    finishedAt: job.finishedAt,
    exitCode: job.exitCode,
    stdout: job.stdout.trim(),
    stderr: job.stderr.trim(),
  };
}

function recordCompletedJob({ film, chapter, preview, result }) {
  const id = `render-${nextJobId++}`;
  const job = {
    id,
    status: result.code === 0 ? "completed" : "failed",
    film,
    chapter,
    preview,
    startedAt: new Date().toISOString(),
    finishedAt: new Date().toISOString(),
    exitCode: result.code,
    stdout: result.stdout,
    stderr: result.stderr,
  };
  jobs.set(id, job);
  setTimeout(() => { if (jobs.get(id) === job) jobs.delete(id); }, JOB_RETENTION_MS).unref();
  return id;
}

function commandResult(result) {
  return {
    ok: result.code === 0 && !result.timedOut,
    exitCode: result.code,
    timedOut: result.timedOut,
    stdout: result.stdout.trim(),
    stderr: result.stderr.trim(),
  };
}

async function preflight(film, chapter, preview, checkRender) {
  const root = filmPath(film);
  const checks = [];
  const plan = await python("film/plan_check.py", [join(projectRelative(film), "SHOT-PLAN.md")]);
  checks.push({ name: "shot_plan", ...commandResult(plan) });

  const lint = await run("node", [join(TOOLS, "film/chinfo.mjs"), String(chapter), "--lint", "--captions"], { cwd: root });
  let lintResult = commandResult(lint);
  if (lint.code === 0) {
    try {
      const info = JSON.parse(lint.stdout);
      const lintErrors = info.lint?.errors;
      lintResult = {
        ...lintResult,
        lintErrors: Array.isArray(lintErrors) ? lintErrors : [],
        lintWarnings: Array.isArray(info.lint?.warnings) ? info.lint.warnings : [],
        ok: Array.isArray(lintErrors) && lintErrors.length === 0,
      };
    } catch {
      lintResult = { ...lintResult, ok: false, stderr: `${lintResult.stderr}\ninvalid chapter JSON`.trim() };
    }
  }
  checks.push({ name: "chapter_lint", ...lintResult });

  if (checkRender) {
    const nn = chapterName(chapter);
    const renderDir = preview ? "render/preview" : "render";
    const video = join(root, renderDir, `${nn}-picture.mp4`);
    const info = join(root, renderDir, `${nn}-info.json`);
    if (!existsSync(video) || !existsSync(info)) {
      checks.push({ name: "render_gates", ok: false, error: "render output or info file is missing" });
    } else {
      checks.push({ name: "render_gates", ...(await qualityGates(root, chapter, preview)) });
    }
  }
  return { film, chapter, preview, passed: checks.every((check) => check.ok), checks };
}

async function qualityGates(root, chapter, preview) {
  const nn = chapterName(chapter);
  const renderDir = preview ? "render/preview" : "render";
  const video = `${renderDir}/${nn}-picture.mp4`;
  const info = `${renderDir}/${nn}-info.json`;
  const commands = [
    ["frame_check", await python("film/frame_check.py", [String(chapter), "--video", video, "--info", info, ...(preview ? ["--dark", "0.465"] : [])], { cwd: root })],
    ["qa_motion", await python("qa_motion.py", [video], { cwd: root })],
    ["brightness", await python("film/brightness.py", [video], { cwd: root })],
  ];
  const results = Object.fromEntries(commands.map(([key, result]) => [key, commandResult(result)]));
  return { ok: commands.every(([, result]) => result.code === 0), results };
}

function python(script, args, options) {
  return run(PYTHON, [join(TOOLS, script), ...args], options);
}

function bash(script, args, options) {
  return run("bash", [join(TOOLS, script), ...args], options);
}

function projectRelative(slug) {
  return `projects/${slug}`;
}

function chapterNumber(value) {
  const chapter = Number(value);
  if (!Number.isInteger(chapter) || chapter < 1) throw new Error("chapter must be a positive integer");
  return chapter;
}

function chapterName(chapter) {
  return `ch${String(chapter).padStart(2, "0")}`;
}

function artifactPath(slug, name, chapter) {
  const root = filmPath(slug);
  const allowed = {
    "film.json": "film.json",
    "shot-plan": "SHOT-PLAN.md",
    "board-report": "board/board.txt",
  };
  if (name in allowed) return join(root, allowed[name]);
  const ch = chapterNumber(chapter);
  const nn = chapterName(ch);
  const files = {
    "preview-log": `render/preview/${nn}-render.log`,
    "preview-check": `render/preview/${nn}-check.txt`,
    "preview-motion": `render/preview/${nn}-qa.txt`,
    "preview-brightness": `render/preview/${nn}-bright.txt`,
    "render-log": `render/${nn}-render.log`,
    "render-check": `render/${nn}-check.txt`,
    "render-motion": `render/${nn}-qa.txt`,
    "render-brightness": `render/${nn}-bright.txt`,
  };
  if (!(name in files)) throw new Error("unknown artifact name");
  return join(root, files[name]);
}

function safeArtifactPath(slug, path) {
  const root = realpathSync(filmPath(slug));
  const actual = realpathSync(path);
  const rel = relative(root, actual);
  if (rel.startsWith("..") || rel.includes(":")) throw new Error("artifact points outside the film");
  return actual;
}

const slugProperty = { type: "string", description: "Film slug under projects/" };
const chapterProperty = { type: "integer", minimum: 1, description: "Chapter number" };
const tools = [
  {
    name: "list_films",
    description: "List film projects available under projects/. Read-only.",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "inspect_film",
    description: "Read a film's metadata and chapter files. Read-only.",
    inputSchema: { type: "object", properties: { film: slugProperty }, required: ["film"], additionalProperties: false },
  },
  {
    name: "validate_shot_plan",
    description: "Run the required shot-plan grammar check. A nonzero result means the plan is not ready.",
    inputSchema: { type: "object", properties: { film: slugProperty }, required: ["film"], additionalProperties: false },
  },
  {
    name: "preflight",
    description: "Run the required plan and chapter checks before rendering, optionally including all render quality gates.",
    inputSchema: {
      type: "object",
      properties: {
        film: slugProperty,
        chapter: chapterProperty,
        preview: { type: "boolean", default: true },
        check_render: { type: "boolean", default: false },
      },
      required: ["film", "chapter"],
      additionalProperties: false,
    },
  },
  {
    name: "inspect_chapter",
    description: "Load a chapter with lint and caption information. Read-only.",
    inputSchema: { type: "object", properties: { film: slugProperty, chapter: chapterProperty }, required: ["film", "chapter"], additionalProperties: false },
  },
  {
    name: "build_board",
    description: "Render and check one storyboard still per shot. Writes under the film's board/ directory.",
    inputSchema: { type: "object", properties: { film: slugProperty }, required: ["film"], additionalProperties: false },
  },
  {
    name: "approve_board",
    description: "Record explicit human approval of the current storyboard board before rendering.",
    inputSchema: {
      type: "object",
      properties: { film: slugProperty },
      required: ["film"],
      additionalProperties: false,
    },
  },
  {
    name: "build_toon",
    description: "Rebuild web/toon.js after character, extension, or cast changes.",
    inputSchema: { type: "object", properties: { film: slugProperty }, required: ["film"], additionalProperties: false },
  },
  {
    name: "render_preview",
    description: "Render a 540x960 preview chapter and run the existing render gates. This writes media and may take several minutes.",
    inputSchema: { type: "object", properties: { film: slugProperty, chapter: chapterProperty }, required: ["film", "chapter"], additionalProperties: false },
  },
  {
    name: "start_render",
    description: "Start an asynchronous preview or full render and return a job id. Poll with get_render_status.",
    inputSchema: {
      type: "object",
      properties: {
        film: slugProperty,
        chapter: chapterProperty,
        preview: { type: "boolean", default: true },
        confirmed: { type: "boolean", description: "Must be true for a full render after preview approval" },
        preview_job_id: { type: "string", description: "Approved preview job id required for a full render" },
      },
      required: ["film", "chapter"],
      additionalProperties: false,
    },
  },
  {
    name: "approve_preview",
    description: "Record explicit approval of a completed, passing preview before a full render.",
    inputSchema: {
      type: "object",
      properties: { job_id: { type: "string", description: "Completed preview job id" } },
      required: ["job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "get_render_status",
    description: "Get the status, output, and exit code of an asynchronous render job.",
    inputSchema: {
      type: "object",
      properties: { job_id: { type: "string", description: "Job id returned by start_render" } },
      required: ["job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "cancel_render",
    description: "Cancel a running asynchronous render job.",
    inputSchema: {
      type: "object",
      properties: { job_id: { type: "string", description: "Job id returned by start_render" } },
      required: ["job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "render_full",
    description: "Render a full-size chapter. Requires explicit confirmation after the preview has been reviewed and passed.",
    inputSchema: {
      type: "object",
      properties: {
        film: slugProperty,
        chapter: chapterProperty,
        confirmed: { type: "boolean", description: "Must be true after human preview approval" },
        preview_job_id: { type: "string", description: "Approved preview job id" },
      },
      required: ["film", "chapter", "confirmed", "preview_job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "run_quality_gates",
    description: "Run frame, calm-camera, and brightness checks against an existing preview or full render.",
    inputSchema: {
      type: "object",
      properties: { film: slugProperty, chapter: chapterProperty, preview: { type: "boolean", default: true } },
      required: ["film", "chapter"],
      additionalProperties: false,
    },
  },
  {
    name: "get_artifact",
    description: "Read an allowlisted report or log generated by the film pipeline.",
    inputSchema: {
      type: "object",
      properties: {
        film: slugProperty,
        name: { type: "string", enum: ["film.json", "shot-plan", "board-report", "preview-log", "preview-check", "preview-motion", "preview-brightness", "render-log", "render-check", "render-motion", "render-brightness"] },
        chapter: chapterProperty,
      },
      required: ["film", "name"],
      additionalProperties: false,
    },
  },
];

async function callTool(name, args) {
  if (name === "list_films") {
    if (!existsSync(PROJECTS)) return text([]);
    const films = readdirSync(PROJECTS, { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(entry.name))
      .map((entry) => entry.name);
    return text(films);
  }

  if (name === "inspect_film") {
    const root = filmPath(args.film);
    const metadataPath = join(root, "film.json");
    const metadata = existsSync(metadataPath)
      ? JSON.parse(readFileSync(safeArtifactPath(args.film, metadataPath), "utf8").replace(/^\uFEFF/, ""))
      : null;
    const chapters = existsSync(join(root, "chapters"))
      ? readdirSync(join(root, "chapters")).filter((file) => /^ch\d+\.js$/.test(file)).sort()
      : [];
    return text({ film: args.film, path: root, metadata, chapters });
  }

  const root = filmPath(args.film);
  if (name === "preflight") {
    const chapter = chapterNumber(args.chapter);
    const result = await preflight(args.film, chapter, args.preview !== false, args.check_render === true);
    return result.passed ? text(result) : { ...text(result), isError: true };
  }
  if (name === "approve_board") {
    const board = join(root, "board", "board.txt");
    if (!existsSync(board)) return failure("build_board must complete before board approval");
    const report = readFileSync(board, "utf8");
    if (/\bFAIL\b/.test(report)) return failure("board has failing checks");
    const fingerprint = boardFingerprint(args.film);
    if (boardBuilds.get(args.film) !== fingerprint) return failure("board must be rebuilt after source changes");
    boardApprovals.set(args.film, fingerprint);
    return text({ film: args.film, approved: true });
  }
  if (name === "validate_shot_plan") {
    return text(commandResult(await python("film/plan_check.py", [join(projectRelative(args.film), "SHOT-PLAN.md")])));
  }
  if (name === "inspect_chapter") {
    const chapter = chapterNumber(args.chapter);
    const result = await run("node", [join(TOOLS, "film/chinfo.mjs"), String(chapter), "--lint", "--captions"], { cwd: root });
    const output = result.stdout.trim();
    if (result.code === 0) {
      try { return text({ ...JSON.parse(output), command: commandResult(result) }); } catch { return text(commandResult(result)); }
    }
    return failure(JSON.stringify(commandResult(result), null, 2));
  }
  if (name === "build_board") {
    boardApprovals.delete(args.film);
    const result = await python("film/board.py", [projectRelative(args.film)]);
    if (result.code === 0) boardBuilds.set(args.film, boardFingerprint(args.film));
    return text(commandResult(result));
  }
  if (name === "build_toon") {
    return text(commandResult(await python("build_toon.py", [projectRelative(args.film)])));
  }
  if (name === "render_preview" || name === "render_full") {
    const chapter = chapterNumber(args.chapter);
    const key = renderKey(args.film, chapter);
    if (!hasBoardApproval(args.film)) return failure("board approval is required before rendering");
    const ready = await preflight(args.film, chapter, true, false);
    if (!ready.passed) return { ...text(ready), isError: true };
    if (name === "render_full") {
      if (args.confirmed !== true) return failure("full rendering requires confirmed=true after preview approval");
      const previewJob = args.preview_job_id && jobs.get(args.preview_job_id);
      if (!previewJob?.approved || previewJob.film !== args.film || previewJob.chapter !== chapter || !previewJob.preview) {
        return failure("full rendering requires approve_preview on a completed passing preview job");
      }
    }
    const flags = name === "render_preview" ? ["--preview"] : [];
    const result = await runRender([projectRelative(args.film), String(chapter), ...flags], key);
    const output = commandResult(result);
    if (name === "render_preview") {
      output.preview_job_id = recordCompletedJob({ film: args.film, chapter, preview: true, result });
    }
    return text(output);
  }
  if (name === "start_render") {
    const chapter = chapterNumber(args.chapter);
    const preview = args.preview !== false;
    const key = renderKey(args.film, chapter);
    if (!hasBoardApproval(args.film)) return failure("board approval is required before rendering");
    const ready = await preflight(args.film, chapter, true, false);
    if (!ready.passed) return { ...text(ready), isError: true };
    if (!preview && args.confirmed !== true) return failure("full rendering requires confirmed=true after preview approval");
    const previewJob = args.preview_job_id && jobs.get(args.preview_job_id);
    if (!preview && (!previewJob?.approved || previewJob.film !== args.film || previewJob.chapter !== chapter || !previewJob.preview)) {
      return failure("full rendering requires approve_preview on a completed passing preview job");
    }
    const flags = preview ? ["--preview"] : [];
    const id = startJob("bash", [join(TOOLS, "film/render_ch.sh"), projectRelative(args.film), String(chapter), ...flags], { key, film: args.film, chapter, preview });
    return text({ id, status: "running", preview, chapter: args.chapter });
  }
  if (name === "approve_preview") {
    const job = jobs.get(args.job_id);
    if (!job) return failure(`render job does not exist: ${args.job_id}`);
    if (!job.preview || job.status !== "completed" || job.exitCode !== 0) {
      return failure("only a completed passing preview job can be approved");
    }
    job.approved = true;
    return text(jobResult(job));
  }
  if (name === "get_render_status") {
    const job = jobs.get(args.job_id);
    if (!job) return failure(`render job does not exist: ${args.job_id}`);
    return text(jobResult(job));
  }
  if (name === "cancel_render") {
    const job = jobs.get(args.job_id);
    if (!job) return failure(`render job does not exist: ${args.job_id}`);
    if (job.status === "running") {
      job.status = "cancelled";
      killProcessTree(job.child);
      return text(jobResult(job));
    }
    return text(jobResult(job));
  }
  if (name === "run_quality_gates") {
    const chapter = chapterNumber(args.chapter);
    const preview = args.preview !== false;
    return text(await qualityGates(root, chapter, preview));
  }
  if (name === "get_artifact") {
    const path = artifactPath(args.film, args.name, args.chapter);
    if (!existsSync(path)) return failure(`artifact does not exist: ${args.name}`);
    const safePath = safeArtifactPath(args.film, path);
    return text({ name: args.name, path: safePath, content: readFileSync(safePath, "utf8") });
  }
  throw new Error(`unknown tool: ${name}`);
}

const server = new Server(
  { name: "tatay-toon", version: "0.1.0" },
  { capabilities: { tools: {} }, instructions: "Use Tatay-toon in order: validate the shot plan, build the board, wait for human approval, rebuild the toon bundle when needed, render a preview, run all quality gates, then render full size only after explicit approval. Never expose secrets or use arbitrary paths." },
);

server.setRequestHandler(ListToolsRequestSchema, async () => ({ tools }));
server.setRequestHandler(CallToolRequestSchema, async (request) => {
  try {
    return await callTool(request.params.name, request.params.arguments || {});
  } catch (error) {
    return failure(error instanceof Error ? error.message : String(error));
  }
});

await server.connect(new StdioServerTransport());
