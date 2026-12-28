#!/usr/bin/env python3
"""Install the tatay-toon development dependencies."""
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "tools"
VENV = ROOT / ".venv"
PY_MODULES = {"numpy": "numpy", "PIL": "Pillow", "cv2": "opencv-python", "soundfile": "soundfile"}
WINDOWS_DOWNLOADS = {
    "Python": "https://www.python.org/downloads/windows/",
    "Node.js": "https://nodejs.org/en/download/",
    "FFmpeg": "https://ffmpeg.org/download.html",
    "Git for Windows": "https://git-scm.com/download/win",
}


def run(cmd, *, sudo=False, cwd=None):
    if sudo and getattr(os, "geteuid", lambda: 1)() != 0:
        cmd = ["sudo", *cmd]
    print("+", " ".join(cmd))
    subprocess.run(cmd, check=True, cwd=cwd)


def missing(names):
    return [name for name in names if shutil.which(name) is None]


def linux_packages(release=None):
    os_release = {}
    if release is None:
        try:
            release = Path("/etc/os-release").read_text().splitlines()
        except OSError:
            release = []
    for line in release:
        if "=" in line:
            key, value = line.split("=", 1)
            os_release[key] = value.strip('"')
    ident = f"{os_release.get('ID', '')} {os_release.get('ID_LIKE', '')}".lower()
    if "opensuse" in ident or "suse" in ident:
        return ["zypper", ["zypper", "--non-interactive", "install", "-y",
                           "python3", "python3-pip", "nodejs", "npm", "ffmpeg", "git", "bash"]]
    if any(x in ident for x in ("fedora", "rhel", "centos", "rocky", "almalinux")):
        return ["dnf", ["dnf", "install", "-y", "python3", "python3-pip", "nodejs", "npm", "ffmpeg", "git", "bash"]]
    if any(x in ident for x in ("debian", "ubuntu", "linuxmint")):
        return ["apt-get", ["apt-get", "install", "-y", "python3", "python3-pip", "python3-venv", "nodejs", "npm", "ffmpeg", "git", "bash"]]
    return None, None


def install_system_tools():
    required = ["node", "npm", "ffmpeg", "git", "bash"]
    venv_ready = subprocess.run(
        [sys.executable, "-c", "import venv, ensurepip"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    ).returncode == 0
    if not missing(required) and venv_ready:
        return
    if sys.platform.startswith("linux"):
        manager, install = linux_packages()
        if not manager:
            raise SystemExit("Unsupported Linux distribution; install node, npm, ffmpeg, python3, and pip manually.")
        if manager == "apt-get":
            run(["apt-get", "update"], sudo=True)
        try:
            run(install, sudo=True)
        except subprocess.CalledProcessError as e:
            raise SystemExit(f"{manager} could not install the required packages. On RHEL, enable an FFmpeg repository first.") from e
    elif sys.platform == "darwin":
        if not shutil.which("brew"):
            raise SystemExit("Install Homebrew from https://brew.sh/ then rerun: python3 tools/setup.py")
        run(["brew", "install", "python", "node", "ffmpeg"])
    elif sys.platform == "win32":
        print("Install the missing Windows tools, then rerun this script:")
        for name, url in WINDOWS_DOWNLOADS.items():
            print(f"  {name}: {url}")
        raise SystemExit(2)
    else:
        raise SystemExit(f"Unsupported operating system: {platform.system()}")


def install_python_modules():
    py = VENV / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    if not py.exists():
        run([sys.executable, "-m", "venv", str(VENV)])
    wanted = []
    for module, package in PY_MODULES.items():
        check = subprocess.run(
            [str(py), "-c", f"import importlib.util; raise SystemExit(importlib.util.find_spec({module!r}) is None)"],
            check=False,
        )
        if check.returncode:
            wanted.append(package)
    if not wanted:
        print(f"Python environment ready: {VENV}")
        return
    run([str(py), "-m", "pip", "install", *wanted])
    print(f"Python packages installed in {VENV}. Activate it before running Python tools.")


def install_node_modules():
    run(["npm", "install"], cwd=TOOLS)
    run(["npx", "playwright", "install", "chromium"], cwd=TOOLS)


def main():
    install_system_tools()
    install_python_modules()
    install_node_modules()
    print("tatay-toon dependencies are ready.")


if __name__ == "__main__":
    main()
