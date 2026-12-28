// GPU render on Windows: node render_pc.mjs frames 0-2994            (kit default: ./web, 1080x1920, canvas #c, playwright from node_modules)
// Parameters (all optional, the kit default is unchanged when none are set):
//   spec may be a list: "0-120,300,410-420"
//   VIEW_W / VIEW_H   viewport (default 1080x1920)           WEBROOT  folder served as / (default ./web)      PAGE  page to open (default index.html)
//   CANVAS            canvas id to save (default c)          PW       path or file:// URL of the playwright module (default 'playwright')
//   QUALITY           jpeg quality 0..1 (default 0.95)       RESUME=1 skip frames that exist           NOCAPT=1 render without captions (stills)
import fs from 'fs'; import path from 'path'; import { pathToFileURL } from 'url';
import { serveRoot } from './serve_root.mjs';
const PWMOD = process.env.PW ? (process.env.PW.startsWith('file:') ? process.env.PW : pathToFileURL(path.resolve(process.env.PW)).href) : 'playwright';
const { chromium } = await import(PWMOD);
const [,, outdir = 'frames', spec = '0-2994'] = process.argv;
fs.mkdirSync(outdir, { recursive: true });
const frames = []; for (const part of spec.split(',')) { if (part.includes('-')) { const [a, b] = part.split('-').map(Number); for (let f = a; f <= b; f++) frames.push(f); } else frames.push(+part); }
const b = frames[frames.length - 1];
const root = path.resolve(process.env.WEBROOT || 'web'), CANVAS = process.env.CANVAS || 'c', Q = +(process.env.QUALITY || 0.95);
const VW = +(process.env.VIEW_W || 1080), VH = +(process.env.VIEW_H || 1920);
const PAGE = process.env.PAGE || `index.html?w=${VW}&h=${VH}`;
const MIME = { '.js': 'text/javascript', '.mjs': 'text/javascript', '.html': 'text/html', '.woff2': 'font/woff2', '.json': 'application/json' };
const srv = serveRoot(root, MIME).listen(0);
await new Promise(r => srv.on('listening', r));
const ARGS = ['--use-angle=d3d11', '--enable-gpu', '--ignore-gpu-blocklist'];
const BRAVE = [process.env['ProgramFiles'] + '\BraveSoftware\Brave-Browser\Application\brave.exe', process.env['LOCALAPPDATA'] + '\BraveSoftware\Brave-Browser\Application\brave.exe'];
let br = null;
try { br = await chromium.launch({ channel: 'msedge', args: ARGS }); console.log('Using Microsoft Edge'); } catch (e) { console.log('Edge not available, trying Brave...'); }
for (const p of BRAVE) { if (br) break; if (fs.existsSync(p)) { try { br = await chromium.launch({ executablePath: p, args: ARGS }); console.log('Using Brave'); } catch (e) {} } }
if (!br) br = await chromium.launch({ args: ARGS });
const pg = await br.newPage({ viewport: { width: VW, height: VH } });
pg.on('pageerror', e => console.log('ERR', e.message)); pg.on('console', m => { const t = m.text(); if (/^(ERR|REJ|WARN|PAGE)/.test(t) || process.env.VERBOSE) console.log('PAGE', t); });
await pg.goto(`http://localhost:${srv.address().port}/${PAGE}`);
await pg.waitForFunction(() => window.ready || window.err, null, { timeout: 300000 });
if (await pg.evaluate(() => window.err)) { console.log('page error:', await pg.evaluate(() => window.err)); await br.close(); srv.close(); process.exit(1); }
console.log('GPU:', await pg.evaluate(() => { const g = document.createElement('canvas').getContext('webgl'); const d = g && g.getExtension('WEBGL_debug_renderer_info'); return d ? g.getParameter(d.UNMASKED_RENDERER_WEBGL) : 'unknown'; }));
if (process.env.PRE) await pg.evaluate(process.env.PRE);   // optional debug snippet run once after load
const t0 = Date.now(); let n = 0;
for (const f of frames) {
  const out = path.join(outdir, `f${String(f).padStart(4, '0')}.jpg`);
  if (process.env.RESUME && fs.existsSync(out)) continue;
  const d = await pg.evaluate(([f, cid, q, nc]) => { window.renderFrame(f, nc ? { captions: false } : {}); return document.getElementById(cid).toDataURL('image/jpeg', q); }, [f, CANVAS, Q, !!process.env.NOCAPT]);
  fs.writeFileSync(out, Buffer.from(d.split(',')[1], 'base64')); n++;
  if (n % 25 === 0) console.log(`frame ${f}/${b}  ${((Date.now() - t0) / n / 1000).toFixed(2)} s/frame`);
}
console.log(`done ${n} frames in ${((Date.now() - t0) / 1000).toFixed(0)} s`); await br.close(); srv.close();
