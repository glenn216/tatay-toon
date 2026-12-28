import ast
import runpy
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ast.parse((ROOT / "tools/setup.py").read_text())
setup = runpy.run_path(ROOT / "tools/setup.py", run_name="setup_module")
assert setup["linux_packages"](["ID=opensuse-leap"])[0] == "zypper"
assert setup["linux_packages"](["ID=ubuntu"])[0] == "apt-get"
assert setup["linux_packages"](["ID=fedora"])[0] == "dnf"

with tempfile.TemporaryDirectory() as td:
    root = Path(td) / "web"
    root.mkdir()
    (root / "ok.txt").write_text("ok")
    alias = Path(td) / "web-alias"
    try:
        (root / "link").symlink_to("/etc")
        alias.symlink_to(root, target_is_directory=True)
    except OSError:
        pass
    else:
        script = (
            "import { serveRoot } from './tools/serve_root.mjs';"
            "const s=serveRoot(process.argv[1],{}).listen(0,()=>console.log(s.address().port));"
        )
        server = subprocess.Popen(["node", "--input-type=module", "-e", script, str(alias)], stdout=subprocess.PIPE, text=True)
        port = int(server.stdout.readline())
        try:
            assert urllib.request.urlopen(f"http://127.0.0.1:{port}/ok.txt").read() == b"ok"
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/link/passwd")
                raise AssertionError("symlink escaped the server root")
            except urllib.error.HTTPError as e:
                assert e.code == 404
        finally:
            server.terminate()
            server.wait()

bad = subprocess.run([sys.executable, str(ROOT / "tools/new_film.py"), "../../outside"], capture_output=True, text=True)
assert bad.returncode != 0 and "slug" in bad.stderr
assert "python3 -c" not in (ROOT / "tools/film/render_ch.sh").read_text()

with tempfile.TemporaryDirectory() as td:
    video = Path(td) / "dark.mp4"
    subprocess.run([
        "ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi",
        "-i", "color=c=black:s=16x16:r=1:d=1", str(video),
    ], check=True)
    dark = subprocess.run([sys.executable, str(ROOT / "tools/film/brightness.py"), str(video)])
    assert dark.returncode != 0

print("pipeline checks: PASS")
