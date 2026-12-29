import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";

const server = spawn(process.execPath, ["mcp/server.mjs"], { cwd: process.cwd(), stdio: ["pipe", "pipe", "pipe"] });
const fixture = join(process.cwd(), "..", "projects", "mcp-test");
const validFixture = join(process.cwd(), "..", "projects", "mcp-valid");
await mkdir(fixture, { recursive: true });
await mkdir(join(fixture, "board"), { recursive: true });
await writeFile(join(fixture, "film.json"), JSON.stringify({ title: "MCP test", chapters: [] }));
await writeFile(join(fixture, "SHOT-PLAN.md"), "draft\n");
await writeFile(join(fixture, "board", "board.txt"), "all checks clear\n");
await rm(validFixture, { recursive: true, force: true });
const runFile = promisify(execFile);
await runFile(process.platform === "win32" ? "py" : "python3", ["new_film.py", "mcp-valid", "MCP valid"], { cwd: process.cwd() });
let buffer = "";
const messages = [];
server.stdout.on("data", (chunk) => {
  buffer += chunk;
  for (;;) {
    const end = buffer.indexOf("\n");
    if (end < 0) break;
    const line = buffer.slice(0, end).trim();
    buffer = buffer.slice(end + 1);
    if (line) messages.push(JSON.parse(line));
  }
});
const waitFor = async (id) => {
  for (let i = 0; i < 50; i += 1) {
    const message = messages.find((item) => item.id === id);
    if (message) return message;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`timed out waiting for response ${id}`);
};
const send = (message) => server.stdin.write(`${JSON.stringify(message)}\n`);

send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "test", version: "1" } } });
await waitFor(1);
send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
send({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} });
const listed = await waitFor(2);
assert.equal(listed.result.tools.length, 16);
assert.ok(listed.result.tools.some((tool) => tool.name === "render_preview"));
assert.ok(listed.result.tools.some((tool) => tool.name === "start_render"));
assert.ok(listed.result.tools.some((tool) => tool.name === "preflight"));
assert.ok(listed.result.tools.some((tool) => tool.name === "approve_board"));
const fullTool = listed.result.tools.find((tool) => tool.name === "render_full");
assert.ok(fullTool.inputSchema.required.includes("preview_job_id"));
send({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "list_films", arguments: {} } });
const listedFilms = await waitFor(3);
assert.equal(listedFilms.result.isError, undefined);
send({ jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "approve_preview", arguments: { job_id: "missing" } } });
const missingPreview = await waitFor(4);
assert.equal(missingPreview.result.isError, true);
send({ jsonrpc: "2.0", id: 5, method: "tools/call", params: { name: "inspect_film", arguments: { film: "mcp-test" } } });
const inspected = await waitFor(5);
assert.equal(inspected.result.isError, undefined);
send({ jsonrpc: "2.0", id: 6, method: "tools/call", params: { name: "render_full", arguments: { film: "mcp-test", chapter: 1, confirmed: true, preview_job_id: "missing" } } });
const unapprovedFull = await waitFor(6);
assert.equal(unapprovedFull.result.isError, true);
send({ jsonrpc: "2.0", id: 7, method: "tools/call", params: { name: "build_board", arguments: { film: "mcp-test" } } });
const builtBoard = await waitFor(7);
assert.equal(builtBoard.result.isError, undefined);
send({ jsonrpc: "2.0", id: 8, method: "tools/call", params: { name: "approve_board", arguments: { film: "mcp-test" } } });
const approvedBoard = await waitFor(8);
assert.equal(approvedBoard.result.isError, undefined);
await writeFile(join(fixture, "SHOT-PLAN.md"), "changed\n");
send({ jsonrpc: "2.0", id: 9, method: "tools/call", params: { name: "render_preview", arguments: { film: "mcp-test", chapter: 1 } } });
const staleBoard = await waitFor(9);
assert.equal(staleBoard.result.isError, true);
send({ jsonrpc: "2.0", id: 10, method: "tools/call", params: { name: "preflight", arguments: { film: "mcp-valid", chapter: 1 } } });
const validPreflight = await waitFor(10);
assert.equal(validPreflight.result.isError, undefined);
const validResult = JSON.parse(validPreflight.result.content[0].text);
assert.equal(validResult.passed, true);
server.kill();
await once(server, "close");
await rm(fixture, { recursive: true, force: true });
await rm(validFixture, { recursive: true, force: true });
console.log("mcp tests: PASS");
