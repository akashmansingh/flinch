use clap::{Parser, Subcommand};
use flinch_core::agent::loop_logic::{Agent, AgentConfig};
use flinch_core::provider::openai_compat::OpenAiCompatProvider;
use flinch_core::runner::discovery::discover_blender;
use flinch_core::runner::process::{Runner, RunnerConfig};
use flinch_core::store::db::Store;
use serde::Deserialize;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Doctor,
    Harness {
        script: String,
    },
    Run {
        prompt: String,
    },
    Eval {
        #[arg(long)]
        tier: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        /// Independent runs per prompt (averages LLM variance).
        #[arg(long, default_value_t = 1)]
        runs: i64,
        /// Resume the most recent unfinished eval run for this config instead
        /// of starting a new one (skips completed prompt/run pairs).
        #[arg(long)]
        resume: bool,
    },
}

#[derive(Deserialize, Debug)]
struct EvalPrompt {
    id: String,
    tier: String,
    prompt: String,
    #[serde(default)]
    checks: serde_json::Value,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Doctor => {
            println!("Doctor: checking dependencies...");
            let (base_url, model, api_key, blender_bin, _max_tokens) = load_provider_config();
            println!("- Provider: {} ({})", base_url, model);
            let key_status = if api_key.is_empty() {
                "None (local or unauthenticated)"
            } else {
                "Present (configured)"
            };
            println!("- API Key status: {}", key_status);

            // Blender discovery: flinch.toml -> FLINCH_BLENDER_BIN -> OS locations,
            // validated against blender/VERSION when present.
            let pinned = fs::read_to_string("blender/VERSION")
                .ok()
                .map(|s| s.trim().to_string());
            let configured = if blender_bin.is_empty() || blender_bin == "blender" {
                None
            } else {
                Some(std::path::PathBuf::from(&blender_bin))
            };
            match discover_blender(configured.as_deref(), pinned.as_deref()).await {
                Ok(install) => {
                    println!(
                        "- Blender: {} ({})",
                        install.path.display(),
                        install.version_raw
                    );
                    probe_render_engines(&install.path).await;
                }
                Err(e) => println!("- [FAIL] Blender: {}", e),
            }

            let client = reqwest::Client::new();
            let url = format!("{}/models", base_url.trim_end_matches('/'));
            let mut req = client.get(&url);
            if !api_key.is_empty() {
                req = req.header("Authorization", format!("Bearer {}", api_key));
            }
            match req.send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        println!(
                            "  [OK] Provider reachable and authenticated (HTTP {}).",
                            resp.status()
                        );
                    } else {
                        println!("  [WARN] Provider returned status: HTTP {}", resp.status());
                    }
                }
                Err(e) => {
                    println!("  [WARN] Provider connection error: {}", e);
                }
            }
            println!("Doctor check completed.");
        }
        Commands::Harness { script } => {
            let config_str = fs::read_to_string("flinch.toml").unwrap_or_default();
            let app_config: Option<flinch_core::config::AppConfig> =
                toml::from_str(&config_str).ok();
            let blender_bin = app_config
                .map(|c| c.blender.bin)
                .unwrap_or_else(|| "blender".to_string());

            let runner = Runner::new(RunnerConfig {
                blender_bin,
                timeout_sec: 60,
            });
            let code = fs::read_to_string(&script)?;
            let res = runner
                .run_script(&code, None, None, |log| async move {
                    println!("{}", log);
                })
                .await?;
            println!("Harness result: {:#?}", res);
        }
        Commands::Run { prompt } => {
            let agent = setup_agent(None, None)?;
            let res = agent
                .run_task(
                    &prompt,
                    None,
                    |log| async move {
                        println!("{}", log);
                    },
                    |token| async move {
                        use std::io::Write;
                        print!("{}", token);
                        let _ = std::io::stdout().flush();
                    },
                )
                .await?;
            println!("Run completed. Success: {}", res.success);
        }
        Commands::Eval {
            tier,
            id,
            model,
            provider,
            runs,
            resume,
        } => {
            let (base_url, model_name, _key, blender_bin, _mt) = load_provider_config();
            let model_name = model.clone().unwrap_or(model_name);
            let base_url = provider.clone().unwrap_or(base_url);
            let runs = runs.max(1);

            let prompts_data = fs::read_to_string("evals/prompts.json")?;
            let mut eval_prompts: Vec<EvalPrompt> = serde_json::from_str(&prompts_data)?;

            if let Some(ref t) = tier {
                eval_prompts.retain(|p| p.tier == *t);
            }
            if let Some(ref i) = id {
                eval_prompts.retain(|p| p.id == *i);
            }

            // Eval bookkeeping: prompt-file hash, git SHA, pinned Blender version.
            let mut hasher = DefaultHasher::new();
            prompts_data.hash(&mut hasher);
            let prompt_hash = format!("{:016x}", hasher.finish());
            let git_sha = std::process::Command::new("git")
                .args(["rev-parse", "--short", "HEAD"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            let pinned = fs::read_to_string("blender/VERSION")
                .ok()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let blender_version = format!("{} ({})", pinned, blender_bin);

            fs::create_dir_all("evals")?;
            let store = Store::new("evals/flinch-eval.db")
                .map_err(|e| anyhow::anyhow!("eval store: {}", e))?;

            let eval_run_id = if resume {
                match store.latest_unfinished_eval_run(&base_url, &model_name, &prompt_hash) {
                    Ok(Some(id)) => {
                        println!("Resuming eval run {}", id);
                        id
                    }
                    _ => store
                        .create_eval_run(
                            &base_url,
                            &model_name,
                            &blender_version,
                            &prompt_hash,
                            &git_sha,
                            runs,
                            3,
                        )
                        .map_err(|e| anyhow::anyhow!("eval store: {}", e))?,
                }
            } else {
                store
                    .create_eval_run(
                        &base_url,
                        &model_name,
                        &blender_version,
                        &prompt_hash,
                        &git_sha,
                        runs,
                        3,
                    )
                    .map_err(|e| anyhow::anyhow!("eval store: {}", e))?
            };
            let completed = store
                .eval_run_completed_cases(&eval_run_id)
                .map_err(|e| anyhow::anyhow!("eval store: {}", e))?;
            if !completed.is_empty() {
                println!(
                    "{} case(s) already completed; skipping them.",
                    completed.len()
                );
            }

            let agent = setup_agent(Some(model_name.clone()), Some(base_url.clone()))?;

            println!(
                "Starting eval: {} prompts x {} run(s) on {} ({})",
                eval_prompts.len(),
                runs,
                model_name,
                base_url
            );

            let mut executes_at_1 = 0usize;
            let mut pass_at_1 = 0usize;
            let mut pass_at_3 = 0usize;
            let mut ast_rewrite_cases = 0usize;
            let mut ast_rewrite_passed = 0usize;
            let mut total_cases = 0usize;

            let mut results_json = Vec::new();

            'cases: for ep in eval_prompts.iter() {
                for run_index in 0..runs {
                    if completed.contains(&(ep.id.clone(), run_index)) {
                        continue 'cases;
                    }
                    println!(
                        "Evaluating {} run {}/{}: {}",
                        ep.id,
                        run_index + 1,
                        runs,
                        ep.prompt
                    );
                    let spec_str = if ep.checks.is_null() {
                        None
                    } else {
                        Some(serde_json::to_string(&ep.checks)?)
                    };
                    let res = agent
                        .run_task(
                            &ep.prompt,
                            spec_str.as_deref(),
                            |_log| async move {},
                            |_token| async move {},
                        )
                        .await?;

                    // Per-case metrics (one eval_cases row per prompt x run_index).
                    let mut exec1 = false;
                    let mut rewrite_applied = false;
                    if let Some(first) = res.attempts.first() {
                        if let Some(hr) = &first.harness_result {
                            if hr.stage != "syntax"
                                && hr.stage != "runtime"
                                && hr.stage != "timeout"
                            {
                                exec1 = true;
                            }
                        }
                    }
                    for att in &res.attempts {
                        if let Some(hr) = &att.harness_result {
                            if !hr.rewrites.is_empty() {
                                rewrite_applied = true;
                            }
                        }
                    }
                    let p1 = res.success && res.attempts.len() == 1;
                    let pk = res.success;

                    executes_at_1 += exec1 as usize;
                    pass_at_1 += p1 as usize;
                    pass_at_3 += pk as usize;
                    ast_rewrite_cases += rewrite_applied as usize;
                    ast_rewrite_passed += (rewrite_applied && pk) as usize;
                    total_cases += 1;

                    let case_json = serde_json::to_string(&res)?;
                    let _ = store.record_eval_case(
                        &eval_run_id,
                        &ep.id,
                        &ep.tier,
                        run_index,
                        exec1,
                        p1,
                        pk,
                        res.attempts.len() as i64,
                        rewrite_applied,
                        &case_json,
                    );

                    results_json.push(res);
                }
            }

            let _ = store.finish_eval_run(&eval_run_id);

            let pct = |n: usize| -> usize {
                (n * 100).checked_div(total_cases).unwrap_or(0)
            };
            println!("\nEval Results ({} cases):", total_cases);
            println!("Executes@1: {} ({}%)", executes_at_1, pct(executes_at_1));
            println!("Pass@1: {} ({}%)", pass_at_1, pct(pass_at_1));
            println!("Pass@3: {} ({}%)", pass_at_3, pct(pass_at_3));
            println!(
                "AST rewrites applied: {} case(s), {} passed (eval run {})",
                ast_rewrite_cases, ast_rewrite_passed, eval_run_id
            );

            // Write results
            fs::create_dir_all("evals/results")?;
            let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let res_file = format!("evals/results/{}.json", ts);
            let res_str = serde_json::to_string_pretty(&results_json)?;
            fs::write(&res_file, res_str)?;

            println!("Detailed results written to {}", res_file);

            // Generate Markdown table
            fs::create_dir_all("docs")?;
            let mut md = String::new();
            md.push_str("# Evals\n\n");
            md.push_str("| Model | Tier | n | executes@1 | pass@1 | pass@3 (feedback) | AST-rewritten cases |\n");
            md.push_str("|-------|------|---|------------|--------|-------------------|---------------------|\n");

            let tier_name = tier.unwrap_or_else(|| "all".to_string());

            md.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} ({} passed) |\n",
                model_name,
                tier_name,
                total_cases,
                executes_at_1,
                pass_at_1,
                pass_at_3,
                ast_rewrite_cases,
                ast_rewrite_passed
            ));
            fs::write("docs/EVALS.md", md)?;
            println!("Summary written to docs/EVALS.md");
        }
    }

    Ok(())
}

/// Loads provider/blender settings from flinch.toml with env fallbacks.
/// Returns (base_url, model, api_key, blender_bin, max_tokens).
fn load_provider_config() -> (String, String, String, String, Option<u32>) {
    let config_str = fs::read_to_string("flinch.toml").unwrap_or_default();
    let app_config: Option<flinch_core::config::AppConfig> = toml::from_str(&config_str).ok();

    match app_config {
        Some(cfg) => {
            let key = cfg.provider.resolve_api_key();
            (
                cfg.provider.base_url,
                cfg.provider.model,
                key,
                cfg.blender.bin,
                cfg.provider.max_tokens,
            )
        }
        None => {
            let key = std::env::var("NVIDIA_API_KEY")
                .or_else(|_| std::env::var("OPENAI_API_KEY"))
                .unwrap_or_default();
            (
                "http://localhost:11434/v1".to_string(),
                "llama3".to_string(),
                key,
                "blender".to_string(),
                None,
            )
        }
    }
}

/// Probes which render engines actually work headless on this machine by
/// rendering a tiny frame per engine in a single Blender process.
async fn probe_render_engines(blender_bin: &std::path::Path) {
    let probe = r#"
import bpy, os, tempfile
out = []
scene = bpy.context.scene
scene.render.resolution_x = 8
scene.render.resolution_y = 8
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = "PNG"
for eng in ("BLENDER_WORKBENCH", "BLENDER_EEVEE_NEXT", "BLENDER_EEVEE", "CYCLES"):
    try:
        ids = {i.identifier for i in bpy.types.RenderSettings.bl_rna.properties["engine"].enum_items}
        if eng not in ids:
            out.append(eng + ":unavailable")
            continue
        scene.render.engine = eng
        if eng == "CYCLES":
            scene.cycles.samples = 1
            scene.cycles.use_denoising = False
        path = os.path.join(tempfile.mkdtemp(prefix="flinch_probe_"), "t.png")
        scene.render.filepath = path
        bpy.ops.render.render(write_still=True)
        out.append(eng + (":ok" if os.path.isfile(path) else ":nofile"))
    except Exception as e:
        out.append(eng + ":fail:" + type(e).__name__)
print("FLINCH_ENGINE_PROBE|" + "|".join(out))
"#;
    let output = tokio::process::Command::new(blender_bin)
        .args(["-b", "--factory-startup", "--python-expr", probe])
        .output()
        .await;
    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = stdout.lines().find(|l| l.contains("FLINCH_ENGINE_PROBE|")) {
                let payload = line.split("FLINCH_ENGINE_PROBE|").nth(1).unwrap_or("");
                for entry in payload.split('|').filter(|e| !e.is_empty()) {
                    let mut parts = entry.splitn(2, ':');
                    let eng = parts.next().unwrap_or("?");
                    let status = parts.next().unwrap_or("unknown");
                    let label = match eng {
                        "BLENDER_WORKBENCH" => "Workbench",
                        "BLENDER_EEVEE_NEXT" | "BLENDER_EEVEE" => "EEVEE",
                        "CYCLES" => "Cycles (CPU)",
                        _ => eng,
                    };
                    let mark = if status == "ok" { "[OK]" } else { "[--]" };
                    println!("  {} render engine {}: {}", mark, label, status);
                }
            } else {
                println!("  [--] render engine probe produced no output");
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            println!(
                "  [--] render engine probe failed (exit {:?}): {}",
                out.status.code(),
                stderr.lines().last().unwrap_or("")
            );
        }
        Err(e) => println!("  [--] render engine probe could not run: {}", e),
    }
    println!("  (headless default is Workbench; EEVEE may fail without a GPU)");
}

fn setup_agent(
    model_override: Option<String>,
    provider_override: Option<String>,
) -> anyhow::Result<Agent> {
    let system_prompt = fs::read_to_string("prompts/system.md").unwrap_or_default();
    let feedback_prompt = fs::read_to_string("prompts/feedback.md").unwrap_or_default();

    let (mut base_url, mut model, api_key, blender_bin, max_tokens) = load_provider_config();

    if let Some(m) = model_override {
        model = m;
    }
    if let Some(p) = provider_override {
        base_url = p;
    }

    let provider = OpenAiCompatProvider::new(base_url, model, api_key).with_max_tokens(max_tokens);

    let runner = Runner::new(RunnerConfig {
        blender_bin,
        timeout_sec: 60,
    });

    let config = AgentConfig {
        max_attempts: 3,
        system_prompt,
        feedback_prompt_template: feedback_prompt,
    };

    Ok(Agent::new(Arc::new(provider), Arc::new(runner), config))
}
