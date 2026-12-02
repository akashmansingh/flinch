-- Flinch SQLite schema (apply with PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;)

CREATE TABLE IF NOT EXISTS sessions (
    id              TEXT PRIMARY KEY,
    title           TEXT NOT NULL,
    blender_version TEXT NOT NULL,
    provider_base   TEXT NOT NULL,
    model           TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS turns (
    id              TEXT PRIMARY KEY,
    session_id      TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_index      INTEGER NOT NULL,
    user_prompt     TEXT NOT NULL,
    render_engine   TEXT NOT NULL DEFAULT 'WORKBENCH',
    render_samples  INTEGER NOT NULL DEFAULT 16,
    final_ok        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    UNIQUE(session_id, turn_index)
);

CREATE TABLE IF NOT EXISTS attempts (
    id                  TEXT PRIMARY KEY,
    turn_id             TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    attempt_index       INTEGER NOT NULL,
    prompt_hash         TEXT NOT NULL,
    raw_response        TEXT NOT NULL,
    extracted_script    TEXT,
    rewritten_script    TEXT,
    ast_rewrite_count   INTEGER NOT NULL DEFAULT 0,
    harness_stage       TEXT NOT NULL,
    harness_ok          INTEGER NOT NULL DEFAULT 0,
    harness_json        TEXT NOT NULL,
    duration_ms         INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    UNIQUE(turn_id, attempt_index)
);

CREATE TABLE IF NOT EXISTS render_artifacts (
    id              TEXT PRIMARY KEY,
    attempt_id      TEXT NOT NULL REFERENCES attempts(id) ON DELETE CASCADE,
    frame_number    INTEGER NOT NULL,
    engine          TEXT NOT NULL,
    samples         INTEGER NOT NULL,
    width           INTEGER NOT NULL,
    height          INTEGER NOT NULL,
    file_path       TEXT NOT NULL,
    nonblank        INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL
);

-- Resumable 30-prompt benchmark tracking
CREATE TABLE IF NOT EXISTS eval_runs (
    id              TEXT PRIMARY KEY,
    provider_base   TEXT NOT NULL,
    model           TEXT NOT NULL,
    blender_version TEXT NOT NULL,
    prompt_hash     TEXT NOT NULL,
    git_sha         TEXT NOT NULL,
    n_per_prompt    INTEGER NOT NULL DEFAULT 3,
    max_attempts    INTEGER NOT NULL DEFAULT 3,
    started_at      INTEGER NOT NULL,
    finished_at     INTEGER
);

CREATE TABLE IF NOT EXISTS eval_cases (
    eval_run_id         TEXT NOT NULL REFERENCES eval_runs(id) ON DELETE CASCADE,
    prompt_id           TEXT NOT NULL,
    tier                TEXT NOT NULL,
    run_index           INTEGER NOT NULL,
    executes_at_1       INTEGER NOT NULL DEFAULT 0,
    pass_at_1           INTEGER NOT NULL DEFAULT 0,
    pass_at_k           INTEGER NOT NULL DEFAULT 0,
    attempts_used       INTEGER NOT NULL,
    ast_rewrite_applied INTEGER NOT NULL DEFAULT 0,
    result_json         TEXT NOT NULL,
    completed_at        INTEGER NOT NULL,
    PRIMARY KEY (eval_run_id, prompt_id, run_index)
);

CREATE INDEX IF NOT EXISTS idx_turns_session ON turns(session_id, turn_index);
-- NOTE: idx_attempts_turn omitted — the legacy attempts table keys on session_id.
CREATE INDEX IF NOT EXISTS idx_eval_cases_run ON eval_cases(eval_run_id, tier);
