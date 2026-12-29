# tatay-toon

Local film-making toolkit for 2D drawn character cards in an inked 3D Three.js world. It renders vertical 9:16 films on the
GPU at 1080x1920, with a fast 540x960 preview before the full render.

Films made with it include *The story of tax* and *Black and white*. Film projects live in `projects/`, which is not part of this repository.

## Quick start

Commands below are grouped by shell:

- **macOS/Linux:** use Bash and `python3`.
- **Windows PowerShell or CMD:** use `py` for Python commands.
- **Windows rendering:** use Git Bash or WSL because `render_ch.sh` is a Bash script.

### 1. Clone the project

**macOS/Linux, PowerShell, or CMD**

```bash
git clone https://github.com/glenn216/tatay-toon.git
cd tatay-toon
```

### 2. Install dependencies

Run this from the project directory.

**macOS/Linux**

```bash
python3 tools/setup.py
```

**Windows PowerShell or CMD**

```powershell
py tools/setup.py
```

The script detects openSUSE, Fedora/RHEL, Debian/Ubuntu, and macOS, then installs the required system tools, Python packages, npm packages, and Playwright's bundled Chromium. On Windows it prints official download links for anything that must be installed manually.

The Python packages are installed in `.venv`. Activate it before running Python tools:

**macOS/Linux**

```bash
source .venv/bin/activate
```

**Windows PowerShell**

```powershell
.venv\Scripts\Activate.ps1
```

**Windows CMD**

```cmd
.venv\Scripts\activate.bat
```

### 3. Create a film

**macOS/Linux**

```bash
python3 tools/new_film.py my-film "My film"
```

**Windows PowerShell or CMD**

```powershell
py tools/new_film.py my-film "My film"
```

### 4. Plan and render a chapter

**macOS/Linux**

```bash
python3 tools/film/plan_check.py projects/my-film/SHOT-PLAN.md
python3 tools/film/board.py projects/my-film
bash tools/film/render_ch.sh projects/my-film 1 --preview
```

**Windows PowerShell or CMD for planning**

```powershell
py tools/film/plan_check.py projects/my-film/SHOT-PLAN.md
py tools/film/board.py projects/my-film
```

**Windows Git Bash or WSL for rendering**

```bash
bash tools/film/render_ch.sh projects/my-film 1 --preview
```

Render the full-size chapter only after the preview passes:

**macOS/Linux, Git Bash, or WSL**

```bash
bash tools/film/render_ch.sh projects/my-film 1
```

Join chapters from inside the film folder. The `../../` goes from
`projects/my-film/` back to the repository root, then into `tools/film/`.

**macOS/Linux**

```bash
cd projects/my-film
python3 ../../tools/film/join_film.py
python3 ../../tools/film/dissolve_joins.py
```

**Windows PowerShell or CMD**

```powershell
cd projects\my-film
py ..\..\tools\film\join_film.py
py ..\..\tools\film\dissolve_joins.py
```

## How it works

1. Create a film from the starter chapter.
2. Write and validate the shot plan.
3. Build the board and approve one still per shot.
4. Render a preview first.
5. Fix framing, motion, brightness, and other QA failures.
6. Render full size, join chapters, and apply dissolves.

Preview and full-size renders use the same quality gates. See **[RULEBOOK.md](RULEBOOK.md)** for the film and delivery rules.

## Requirements

The setup script installs or checks:

- Python 3 with NumPy, Pillow, OpenCV, and SoundFile
- Node.js and npm
- FFmpeg
- Playwright with its bundled Chromium browser

System browsers such as Chrome, Edge, and Brave are not used. Voice tools additionally need an ElevenLabs key in `.env`.

## Text-to-speech

The voice tool calls ElevenLabs directly and works on Linux, macOS, and Windows. Run it from the repository root so it can find `.env`:

```env
ELEVEN_API_KEY=your-elevenlabs-key
ELEVEN_VOICE_ID=your-voice-id
```

First run without `--yes` to see the estimated credit cost:

**macOS/Linux**

```bash
python3 tools/tts.py script.txt voice.mp3
```

**Windows PowerShell or CMD**

```powershell
py tools/tts.py script.txt voice.mp3
```

Generate the MP3 after approving the cost.

**macOS/Linux**

```bash
python3 tools/tts.py script.txt voice.mp3 --yes
```

**Windows PowerShell or CMD**

```powershell
py tools/tts.py script.txt voice.mp3 --yes
```

You can also pass a voice explicitly with `--voice VOICE_ID`. The generated MP3 can be used by the FFmpeg-based timing and render tools.

## MCP server

The optional MCP server lets an AI client use the existing film pipeline without exposing arbitrary shell commands:

```powershell
cd tools
npm run mcp
```

Configure the MCP client to launch `node` with the absolute path to `tools/mcp/server.mjs`. It exposes shot-plan validation, chapter inspection, board building, board approval, preview/full rendering, quality gates, and allowlisted reports. `preflight` is enforced before rendering and can also rerun all gates on a render. Long renders can use `start_render`, `get_render_status`, and `cancel_render`; full rendering requires `approve_preview` after a passing preview. The required order remains plan, board, board approval, preview, gates, then full-render confirmation.

### Rust control plane (experimental)

The `rust-port` directory contains a Rust MCP control plane that keeps the existing browser renderer, Python QA tools, Bash orchestration, and FFmpeg. It currently enforces the same board, preview, and full-render approval order, with asynchronous `start_render`, `get_render_status`, and `cancel_render` tools:

```powershell
& "$env:USERPROFILE\.cargo\bin\cargo.exe" run --manifest-path rust-port\Cargo.toml -- mcp
```

Set `TATAY_ROOT` when launching it outside the repository root. This is an incremental port, not a replacement for the Three.js renderer.

The first pure-Rust replacement is the shot-plan gate:

```powershell
& "$env:USERPROFILE\.cargo\bin\cargo.exe" run --manifest-path rust-port\Cargo.toml -- plan-check projects\my-film\SHOT-PLAN.md
```

The brightness gate is also ported and calls FFmpeg as an external program:

```powershell
& "$env:USERPROFILE\.cargo\bin\cargo.exe" run --manifest-path rust-port\Cargo.toml -- brightness projects\my-film\render\preview\ch01-picture.mp4
```

The frame QA gate is also available as a Rust command. Run it from a film directory:

```powershell
Push-Location projects\my-film
& "$env:USERPROFILE\.cargo\bin\cargo.exe" run --manifest-path ..\..\rust-port\Cargo.toml -- frame-check 1 --info render\preview\ch01-info.json --video render\preview\ch01-picture.mp4
Pop-Location
```

OpenCV and Whisper bindings will be added when the first native motion and timing ports are implemented; they are intentionally not dependencies of the current control-plane build.

## Project layout
```
characters/    tatay.js (the Tatay toon look), animals.js
engine/web/    the engine page: ink, grade and depth-of-field passes, key/fill/rim light, overlays, captions (copied into each film)
engine/starter the starter chapter, cast, ext and shared props for a new film
tools/         render_pc.mjs (GPU frames), build_toon.py, qa_motion.py (calm-camera gate) + motion.py, new_film.py, tts.py, timing.py, tighten_voice.py, sheet.py
tools/film/    render_ch.sh (--preview), frame_check.py (QA gate), chinfo.mjs, make_cues.py, join_film.py, dissolve_joins.py, sheet_frames.py, brightness.py
projects/      one folder per film (media stay out of git)
```

## Troubleshooting

**Playwright cannot launch Chromium**

Run the browser install directly:

```bash
cd tools
npx playwright install chromium
cd ..
```

**The render stops at a quality gate**

Read the chapter files under `projects/my-film/render/` and fix the reported framing, motion, brightness, or caption issue before rendering full size.

**Python or system packages are missing**

Run `python3 tools/setup.py` again. On Windows, rerun `py tools/setup.py` after installing the links it prints.

## Help and contributing

Start with **[RULEBOOK.md](RULEBOOK.md)** for the production contract and **[CLAUDE.md](CLAUDE.md)** for repository workflow instructions. Keep generated renders, voice files, sound, `.env`, and keys out of Git.

## License

MIT. See **[LICENSE](LICENSE)**. `THIRD_PARTY_NOTICES.md` lists the MIT code this project started from.
