use crate::agent::loop_logic::{AgentResult, AttemptRecord};
use rusqlite::{Connection, Result as SqlResult};
use serde_json;
use std::collections::HashSet;
use std::path::Path;
use uuid::Uuid;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn new<P: AsRef<Path>>(db_path: P) -> SqlResult<Self> {
        let conn = Connection::open(db_path)?;
        // WAL + busy timeout so concurrent CLI evals and desktop session queries
        // never hit SQLITE_BUSY; foreign keys enforce session/attempt cascades.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> SqlResult<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                prompt TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                success BOOLEAN NOT NULL
            );
            CREATE TABLE IF NOT EXISTS attempts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                attempt_number INTEGER NOT NULL,
                script TEXT NOT NULL,
                raw_response TEXT NOT NULL,
                harness_result TEXT,
                FOREIGN KEY(session_id) REFERENCES sessions(id)
            );",
        )?;
        self.ensure_column("attempts", "extracted_script", "TEXT")?;
        self.ensure_column("attempts", "rewritten_script", "TEXT")?;
        self.ensure_column(
            "attempts",
            "ast_rewrite_count",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        // Resumable eval runs + per-case results (see store/migrations.sql).
        self.conn.execute_batch(include_str!("migrations.sql"))?;
        Ok(())
    }

    /// `ALTER TABLE ... ADD COLUMN` guarded by a table_info probe (SQLite has no
    /// `ADD COLUMN IF NOT EXISTS`).
    fn ensure_column(&self, table: &str, column: &str, decl: &str) -> SqlResult<()> {
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info({})", table))?;
        let exists = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|name| name.map(|n| n == column).unwrap_or(false));
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {} ADD COLUMN {} {}", table, column, decl),
                [],
            )?;
        }
        Ok(())
    }

    /// Saves a session and all its attempts atomically within a transaction.
    pub fn save_session(&self, prompt: &str, result: &AgentResult) -> SqlResult<String> {
        let session_id = Uuid::new_v4().to_string();

        // Use a transaction to ensure atomic persistence
        let tx = self.conn.unchecked_transaction()?;

        tx.execute(
            "INSERT INTO sessions (id, prompt, success) VALUES (?1, ?2, ?3)",
            (&session_id, prompt, result.success),
        )?;

        for (i, attempt) in result.attempts.iter().enumerate() {
            let hr_json = attempt
                .harness_result
                .as_ref()
                .map(|hr| serde_json::to_string(hr).unwrap_or_default());
            let rewritten_script = attempt
                .harness_result
                .as_ref()
                .and_then(|hr| hr.rewritten_script.clone());
            let ast_rewrite_count = attempt
                .harness_result
                .as_ref()
                .map(|hr| hr.rewrites.len() as i64)
                .unwrap_or(0);
            tx.execute(
                "INSERT INTO attempts (session_id, attempt_number, script, raw_response, harness_result, extracted_script, rewritten_script, ast_rewrite_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                (
                    &session_id,
                    (i as i32) + 1,
                    &attempt.script,
                    &attempt.raw_response,
                    hr_json,
                    &attempt.extracted_script,
                    &rewritten_script,
                    ast_rewrite_count,
                ),
            )?;
        }

        tx.commit()?;
        Ok(session_id)
    }

    pub fn list_sessions(&self) -> SqlResult<Vec<(String, String, bool, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, prompt, success, created_at FROM sessions ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;

        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row?);
        }
        Ok(sessions)
    }

    pub fn get_session(&self, session_id: &str) -> SqlResult<AgentResult> {
        let mut stmt = self
            .conn
            .prepare("SELECT success, prompt FROM sessions WHERE id = ?1")?;
        let (success, session_prompt): (bool, String) =
            stmt.query_row([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;

        let mut stmt = self.conn.prepare(
            "SELECT script, raw_response, harness_result, extracted_script FROM attempts WHERE session_id = ?1 ORDER BY attempt_number ASC",
        )?;
        let rows = stmt.query_map([session_id], |row| {
            let script: String = row.get(0)?;
            let raw_response: String = row.get(1)?;
            let hr_str: Option<String> = row.get(2)?;
            let extracted_script: Option<String> = row.get(3)?;
            let harness_result = hr_str.and_then(|s| serde_json::from_str(&s).ok());
            Ok(AttemptRecord {
                prompt: session_prompt.clone(),
                raw_response,
                extracted_script,
                script,
                harness_result,
            })
        })?;

        let mut attempts = Vec::new();
        for row in rows {
            attempts.push(row?);
        }

        Ok(AgentResult { success, attempts })
    }

    pub fn delete_session(&self, session_id: &str) -> SqlResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM attempts WHERE session_id = ?1", [session_id])?;
        tx.execute("DELETE FROM sessions WHERE id = ?1", [session_id])?;
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Resumable eval runs (evals/prompts.json benchmark)
    // ------------------------------------------------------------------

    /// Registers a new eval run and returns its id.
    #[allow(clippy::too_many_arguments)]
    pub fn create_eval_run(
        &self,
        provider_base: &str,
        model: &str,
        blender_version: &str,
        prompt_hash: &str,
        git_sha: &str,
        n_per_prompt: i64,
        max_attempts: i64,
    ) -> SqlResult<String> {
        let id = Uuid::new_v4().to_string();
        let now = now_unix();
        self.conn.execute(
            "INSERT INTO eval_runs (id, provider_base, model, blender_version, prompt_hash, git_sha, n_per_prompt, max_attempts, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            (
                &id, provider_base, model, blender_version, prompt_hash, git_sha, n_per_prompt,
                max_attempts, now,
            ),
        )?;
        Ok(id)
    }

    /// Most recent eval run for the same config that never finished — lets an
    /// interrupted `flinch eval` resume where it left off.
    pub fn latest_unfinished_eval_run(
        &self,
        provider_base: &str,
        model: &str,
        prompt_hash: &str,
    ) -> SqlResult<Option<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM eval_runs
             WHERE provider_base = ?1 AND model = ?2 AND prompt_hash = ?3 AND finished_at IS NULL
             ORDER BY started_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query([provider_base, model, prompt_hash])?;
        rows.next()?.map(|r| r.get(0)).transpose()
    }

    /// `(prompt_id, run_index)` pairs already completed for a run — used to
    /// resume interrupted evals without re-running finished cases.
    pub fn eval_run_completed_cases(&self, run_id: &str) -> SqlResult<HashSet<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT prompt_id, run_index FROM eval_cases WHERE eval_run_id = ?1")?;
        let rows = stmt.query_map([run_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row?);
        }
        Ok(set)
    }

    /// Records one finished eval case. `ast_rewrite_applied` keeps pass rates
    /// honest: cases the compatibility rewriter touched are flagged so raw vs
    /// rewritten pass@1 can be reported separately.
    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_case(
        &self,
        eval_run_id: &str,
        prompt_id: &str,
        tier: &str,
        run_index: i64,
        executes_at_1: bool,
        pass_at_1: bool,
        pass_at_k: bool,
        attempts_used: i64,
        ast_rewrite_applied: bool,
        result_json: &str,
    ) -> SqlResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO eval_cases
             (eval_run_id, prompt_id, tier, run_index, executes_at_1, pass_at_1, pass_at_k,
              attempts_used, ast_rewrite_applied, result_json, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            (
                eval_run_id,
                prompt_id,
                tier,
                run_index,
                executes_at_1 as i64,
                pass_at_1 as i64,
                pass_at_k as i64,
                attempts_used,
                ast_rewrite_applied as i64,
                result_json,
                now_unix(),
            ),
        )?;
        Ok(())
    }

    pub fn finish_eval_run(&self, run_id: &str) -> SqlResult<()> {
        self.conn.execute(
            "UPDATE eval_runs SET finished_at = ?1 WHERE id = ?2",
            (now_unix(), run_id),
        )?;
        Ok(())
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_save_and_get_session() {
        let store = Store::new(":memory:").expect("Failed to create in-memory store");
        let result = AgentResult {
            success: true,
            attempts: vec![AttemptRecord {
                prompt: "A rotating gold cylinder".to_string(),
                raw_response: "```python\nimport bpy\n```".to_string(),
                extracted_script: None,
                script: "import bpy\n".to_string(),
                harness_result: None,
            }],
        };

        let session_id = store
            .save_session("A rotating gold cylinder", &result)
            .expect("Failed to save session");

        let loaded = store
            .get_session(&session_id)
            .expect("Failed to get session");

        assert!(loaded.success);
        assert_eq!(loaded.attempts.len(), 1);
        assert_eq!(loaded.attempts[0].prompt, "A rotating gold cylinder");
        assert_eq!(loaded.attempts[0].script, "import bpy\n");
        assert_eq!(
            loaded.attempts[0].raw_response,
            "```python\nimport bpy\n```"
        );
    }
}
