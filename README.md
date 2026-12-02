<h1 align="center">FLINCH</h1>

<p align="center">
  <strong>Native desktop "Cursor for Blender" with an automated execution and self-healing loop.</strong>
</p>

<p align="center">
  <img src="docs/assets/flinch-demo.png" alt="Flinch Desktop Application" width="90%">
</p>

<p align="center">
  <a href="#platform-support">Platform Support</a> •
  <a href="#features">Features</a> •
  <a href="#tech-stack">Tech Stack</a> •
  <a href="#requirements">Requirements</a> •
  <a href="#quick-start">Quick Start</a> •
  <a href="#cli--evals">CLI & Evals</a> •
  <a href="#packaging">Packaging</a> •
  <a href="#under-development">Under Development</a>
</p>

---

## Overview

**Flinch** is an open-source native desktop interface that turns natural language prompts into working Blender 3D and 2D (Grease Pencil) scenes.

Rather than outputting untested Python code, Flinch **executes generated `bpy` scripts inside a headless Blender harness, captures runtime errors and tracebacks, and automatically feeds diagnostics back to the LLM** until the script compiles, passes scene assertions, and renders (or exhausts its attempt budget).

The headline deliverable is **proof**: a reproducible 30-prompt eval reporting `pass@1` (no feedback) vs `pass@3` (execute → feedback → retry), demonstrating that execution feedback measurably improves outcomes.

---

## Platform Support

> [!IMPORTANT]
> **Currently Supported: Windows 10 & 11 (64-bit)**
>
> Process-tree isolation uses Windows Job Objects on Windows and `process_group(0)` + `killpg` on Unix. Blender discovery scans OS-standard install locations on all three platforms. Headless rendering defaults to Workbench, which needs no GPU.

---

## Features

- **Headless Execution & Self-Healing Loop:** Generated `bpy` scripts run headlessly (`blender -b`). Failures, traceback line numbers, scene statistics, and console logs are fed back into the model to self-heal across up to 3 attempts.
- **Auditable AST Compatibility Engine:** A single-pass stdlib analyzer (`blender/ast_compat.py`) rewrites Blender 4.3+/5.2 API drift — Grease Pencil v3 (`bpy.data.grease_pencils_v3`), Principled BSDF 4.x socket renames, modifier/torus/mode fixes — and records **every** rewrite in the result JSON. The Monaco editor shows an "AST Δ" diff of raw vs. rewritten script, and evals flag `ast_rewrite_applied` per case so pass rates are never inflated silently.
- **Live Viewport Canvas:** Interactive preview with frame scrubbing, sequence baking, keyboard transport (Space / ← / →), view presets (camera, front, side, top, iso), shading modes (solid, wireframe, rendered), and MatCap lighting. "Open in Blender" launches the scene in the GUI.
- **Smart Code Editor:** Pitch-black (`flinch-obsidian`) Monaco workbench with syntax highlighting, attempt-over-attempt diff, AST diff mode, per-attempt diagnostics terminal, and a rewrite audit bar.
- **Multi-Engine Scrub Strip:** Evenly-spaced preview frames rendered via Workbench / EEVEE / Cycles (CPU fallback) with an auto-created camera when the script forgets one.
- **Zero Vendor Lock-In:** Pure OpenAI-compatible streaming client (`/v1/chat/completions`) with exponential backoff and jitter. Works with local Ollama or free tiers of NVIDIA NIM, Groq, OpenRouter, and Google AI Studio — no proprietary SDKs, no required API key.
- **Local Persistence:** SQLite (`history.db`) session history with WAL mode, prompts, code revisions, extracted vs. rewritten scripts, and per-attempt diagnostics. Exports `.blend`, `.py`, snapshots, and frame sequences.
- **Reproducible 30-Prompt Eval Suite:** `pass@1` vs `pass@3` across easy, medium, and hard tiers — including Grease Pencil, drivers, particles, shape keys, and constraints. Resumable runs survive free-tier rate limits.

---

## Tech Stack

| Layer | Technology | Details |
|---|---|---|
| **Core Backend** | **Rust** | Tokio async, Reqwest SSE streaming, Rusqlite (bundled SQLite, WAL), Thiserror |
| **Desktop Shell** | **Tauri 2** | Thin wrapper; commands + events (`agent://token`, `blender://log`) over `flinch-core` |
| **Frontend** | **React 19 + TypeScript** | Strict mode (zero `any`), Vite, Tailwind CSS, Zustand, rAF-batched event ingestion |
| **Code Editor** | **Monaco Editor** | `flinch-obsidian` pitch-black theme, attempt & AST diff modes |
| **Package Manager** | **Bun** | Bun 1.x (never npm, yarn, or pnpm) |
| **Blender Harness** | **Python 3 (`bpy`)** | Single execution entrypoint (`blender/harness.py`), `checks.py` assertions, `ast_compat.py` rewriter, `render_controller.py` scrub renderer |
| **Process Isolation** | **Job Objects / process groups** | Windows Job Object `KILL_ON_JOB_CLOSE`; Unix `killpg` SIGTERM → grace → SIGKILL |
| **LLM Engine** | **OpenAI-Compatible** | Plain chat + fenced `python` block extraction; works with any compatible endpoint |
| **Architecture** | **Workspace Monorepo** | Cargo workspace (`crates/flinch-core`, `crates/flinch-cli`) + Tauri app (`apps/desktop`) |

---

## Requirements

1. **OS:** Windows 10/11 64-bit (macOS/Linux process isolation implemented; packaging targets Windows first).
2. **Blender:** [Blender LTS](https://www.blender.org/download/lts/) — pinned to **5.2** in `blender/VERSION`; auto-discovery checks `flinch.toml` → `FLINCH_BLENDER_BIN` → OS install dirs.
3. **Rust:** Stable toolchain (pinned in `rust-toolchain.toml`).
4. **Bun:** Bun 1.x.
5. **C++ Build Tools:** MSVC Build Tools (Tauri bundling) — or the GNU toolchain (`stable-x86_64-pc-windows-gnu`) which links without MSVC.
6. **LLM Provider:** Any OpenAI-compatible endpoint — local Ollama (`http://localhost:11434/v1`) or free cloud tiers.

> A standalone Python install is **not** required — Flinch uses Blender's bundled interpreter.

---

## Quick Start

```bash
# 1. Install dependencies
bun install

# 2. Configure
cp flinch.example.toml flinch.toml
# Edit flinch.toml: [blender].bin and [provider] base_url/model/api_key_env

# 3. Verify everything (Blender discovery, render-engine probe, provider)
cargo run -p flinch-cli -- doctor

# 4. Launch the desktop app
bun run dev
```

---

## CLI & Evals

```bash
cargo run -p flinch-cli -- doctor                        # readiness + engine probe
cargo run -p flinch-cli -- run "a red cube bouncing"      # full agent loop
cargo run -p flinch-cli -- harness path/to/script.py      # one script through the harness

bun run eval -- --tier easy          # eval suite (easy|medium|hard)
bun run eval -- --id med-04          # single prompt
bun run eval -- --runs 3             # N independent runs per prompt
bun run eval -- --resume             # resume last unfinished run (429-safe)
```

Eval runs persist to `evals/flinch-eval.db` (`eval_runs` + `eval_cases`), recording prompt-file hash, git SHA, Blender version, per-case `ast_rewrite_applied`, and full per-attempt JSON in `evals/results/`. Latest results are summarized in [docs/EVALS.md](docs/EVALS.md).

---

## Packaging

```bash
bun run build    # produces the Tauri bundle (NSIS .exe installer on Windows)
```

Artifacts land in `apps/desktop/src-tauri/target/release/bundle/`. The app stores sessions in the OS app-data dir and reads `flinch.toml` / the OS keychain for provider keys — no secrets are written to the repo.

---

## Under Development

- [x] Windows 10/11 support — Job Object process isolation + Blender auto-discovery
- [x] Headless execution & self-healing loop with auditable AST rewrites
- [x] Desktop interface — Monaco workbench, live viewport, session history
- [x] Resumable eval runs with rewrite-aware pass-rate accounting
- [ ] macOS/Linux packaging verification
- [ ] Expanded Grease Pencil v3 prompt templates
- [ ] Full 30-prompt benchmark tables across multiple models

---

## Code Quality & Verification

```bash
bun run check   # bindings + cargo fmt + clippy -D warnings + cargo test + tsc + bun test
bun run build   # production desktop build
pytest blender/tests/   # harness unit tests
```

All architecture rules and coding standards are in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE)
