// Render a sheet page from tools/sheets/ to a PNG:  node tools/sheets/sheet.mjs expressions.html out.png
// Serves the repo root over http (module imports), so it works without file:// flags. Playwright from tools/node_modules.
import path from "path"; import { fileURLToPath, pathToFileURL } from "url";
import { serveRoot } from "../serve_root.mjs";
const here = path.dirname(fileURLToPath(import.meta.url)), root = path.resolve(here, "../..");
const { chromium } = await import(pathToFileURL(path.join(root, "tools/node_modules/playwright/index.mjs")).href);
const [, , pageName = "expressions.html", out = "expressions.png"] = process.argv;
const MIME = { ".js": "text/javascript", ".mjs": "text/javascript", ".html": "text/html" };
const srv = serveRoot(root, MIME).listen(0);
await new Promise((r) => srv.on("listening", r));
const b = await chromium.launch();
const p = await b.newPage({ viewport: { width: 2200, height: 1600 } }); p.on("pageerror", (e) => console.log("PAGE ERROR", e.message));
await p.goto(`http://localhost:${srv.address().port}/tools/sheets/${pageName}`);
await p.waitForFunction(() => document.title === "done", null, { timeout: 20000 });
await (await p.$("canvas")).screenshot({ path: path.resolve(out) }); await b.close(); srv.close(); console.log("saved", out);
