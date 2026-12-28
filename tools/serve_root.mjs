import fs from 'fs';
import http from 'http';
import path from 'path';

export const serveRoot = (root, MIME) => {
  root = fs.realpathSync.native(path.resolve(root));
  return http.createServer((q, s) => {
    let requested;
    try {
      requested = path.resolve(root, `.${decodeURIComponent((q.url || '/').split('?')[0])}`);
    } catch {
      s.writeHead(400);
      return s.end();
    }
    if (requested !== root && !requested.startsWith(root + path.sep)) {
      s.writeHead(404);
      return s.end();
    }
    let file;
    try {
      file = fs.realpathSync.native(requested);
      if (file !== root && !file.startsWith(root + path.sep) || fs.statSync(file).isDirectory()) throw new Error('not a file');
    } catch {
      s.writeHead(404);
      return s.end();
    }
    s.writeHead(200, { 'Content-Type': MIME[path.extname(file)] || 'application/octet-stream' });
    fs.createReadStream(file).pipe(s);
  });
};
