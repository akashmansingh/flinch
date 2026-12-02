use super::process_guard::{configure_command_isolation, ProcessTreeGuard};
use crate::error::{FlinchError, Result};
use crate::harness::{HarnessResult, PreviewOptions};
use std::process::Stdio;
use tempfile::tempdir;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::{timeout, Duration};

pub struct RunnerConfig {
    pub blender_bin: String,
    pub timeout_sec: u64,
}

/// Multi-engine scrub-strip render request (harness `--scrub-*` arguments).
#[derive(Default)]
pub struct ScrubOptions {
    pub dir: String,
    pub engine: String,
    pub samples: u32,
    pub max_frames: u32,
}

#[derive(Default)]
pub struct ExportOptions {
    pub save_blend: Option<String>,
    pub render_image: Option<String>,
    /// View, shading and size for `render_image`; ignored when no image is rendered.
    pub preview: PreviewOptions,
    /// Evenly-spaced scrub frames rendered after the script succeeds.
    pub scrub: Option<ScrubOptions>,
}

pub struct Runner {
    config: RunnerConfig,
}

impl Runner {
    pub fn new(config: RunnerConfig) -> Self {
        Self { config }
    }

    pub fn blender_bin(&self) -> &str {
        &self.config.blender_bin
    }

    pub async fn run_script<F, Fut>(
        &self,
        script: &str,
        spec: Option<&str>,
        export: Option<ExportOptions>,
        mut log_callback: F,
    ) -> Result<HarnessResult>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let dir = tempdir().map_err(FlinchError::IoError)?;
        let script_path = dir.path().join("generated.py");
        let result_path = dir.path().join("result.json");

        fs::write(&script_path, script)
            .await
            .map_err(FlinchError::IoError)?;

        let blender_bin = Self::resolve_blender_binary(&self.config.blender_bin);
        let harness_path = Self::resolve_harness_path();

        let mut cmd = Command::new(&blender_bin);
        cmd.arg("-b")
            .arg("--factory-startup")
            .arg("--python-exit-code")
            .arg("1")
            .arg("--python")
            .arg(&harness_path)
            .arg("--")
            .arg("--script")
            .arg(&script_path)
            .arg("--out")
            .arg(&result_path);

        let spec_path = dir.path().join("spec.json");
        if let Some(spec_str) = spec {
            fs::write(&spec_path, spec_str)
                .await
                .map_err(FlinchError::IoError)?;
            cmd.arg("--spec").arg(&spec_path);
        }

        if let Some(opts) = export {
            if let Some(blend) = opts.save_blend {
                cmd.arg("--save-blend").arg(blend);
            }
            if let Some(img) = opts.render_image {
                cmd.arg("--render-image").arg(img);
                cmd.args(opts.preview.to_args());
            }
            if let Some(scrub) = &opts.scrub {
                cmd.arg("--scrub-dir").arg(&scrub.dir);
                if !scrub.engine.is_empty() {
                    cmd.arg("--scrub-engine").arg(&scrub.engine);
                }
                cmd.arg("--scrub-samples").arg(scrub.samples.to_string());
                cmd.arg("--scrub-frames").arg(scrub.max_frames.to_string());
            }
        }

        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        // Spawn with unified process-tree isolation:
        // Unix: own process group + killpg(SIGTERM -> SIGKILL); Windows: Job Object.
        configure_command_isolation(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| FlinchError::RunnerError(e.to_string()))?;
        let mut guard = ProcessTreeGuard::attach(&child)
            .map_err(|e| FlinchError::RunnerError(e.to_string()))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| FlinchError::RunnerError("stdout not piped".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| FlinchError::RunnerError("stderr not piped".to_string()))?;

        let (tx, mut rx) = tokio::sync::mpsc::channel(100);

        let tx_out = tx.clone();
        tokio::spawn(async move {
            let mut out_reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = out_reader.next_line().await {
                if tx_out.send(format!("[stdout] {}", line)).await.is_err() {
                    break;
                }
            }
        });

        let tx_err = tx.clone();
        tokio::spawn(async move {
            let mut err_reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = err_reader.next_line().await {
                if tx_err.send(format!("[stderr] {}", line)).await.is_err() {
                    break;
                }
            }
        });

        drop(tx);

        let run_task = async {
            let mut child_status = None;
            loop {
                tokio::select! {
                    line_opt = rx.recv() => {
                        match line_opt {
                            Some(line) => log_callback(line).await,
                            None => {
                                if let Some(status) = child_status {
                                    return status;
                                } else {
                                    return child.wait().await;
                                }
                            }
                        }
                    }
                    status = child.wait(), if child_status.is_none() => {
                        child_status = Some(status);
                    }
                }
            }
        };

        let timeout_duration = Duration::from_secs(self.config.timeout_sec);

        match timeout(timeout_duration, run_task).await {
            Ok(Ok(_status)) => {
                // Done normally: disarm so Drop does not kill an exited tree.
                guard.disarm();
            }
            Ok(Err(e)) => {
                let _ = guard
                    .terminate_tree(&mut child, Duration::from_secs(2))
                    .await;
                return Err(FlinchError::RunnerError(e.to_string()));
            }
            Err(_) => {
                // Timeout => SIGTERM, grace period, then SIGKILL the whole tree.
                let _ = guard
                    .terminate_tree(&mut child, Duration::from_secs(2))
                    .await;
                return Ok(HarnessResult {
                    schema: 1,
                    ok: false,
                    stage: "timeout".to_string(),
                    error: Some(crate::harness::ErrorDetail {
                        error_type: "TimeoutError".to_string(),
                        message: "Blender process exceeded timeout".to_string(),
                        traceback: "".to_string(),
                        line: 0,
                    }),
                    stdout: "".to_string(),
                    warnings: vec![],
                    scene_stats: crate::harness::SceneStats {
                        blender_version: "".to_string(),
                        objects: vec![],
                        counts: crate::harness::CountsStat {
                            mesh: 0,
                            light: 0,
                            camera: 0,
                            grease_pencil: 0,
                        },
                        frame_range: (0, 0),
                        fps: 0,
                        keyframe_count: 0,
                    },
                    checks: vec![],
                    duration_ms: (self.config.timeout_sec * 1000) as u32,
                    rewritten_script: None,
                    rewrites: vec![],
                    static_warnings: vec![],
                    render_artifacts: None,
                });
            }
        }

        // Read result.json
        if result_path.exists() {
            let data = fs::read_to_string(&result_path)
                .await
                .map_err(FlinchError::IoError)?;
            let res: HarnessResult = serde_json::from_str(&data).map_err(FlinchError::JsonError)?;
            Ok(res)
        } else {
            Err(FlinchError::RunnerError(
                "result.json not found".to_string(),
            ))
        }
    }

    pub fn resolve_blender_binary(path_str: &str) -> String {
        let p = std::path::Path::new(path_str);
        if p.is_dir() {
            let exe = p.join("blender.exe");
            if exe.exists() {
                return exe.to_string_lossy().to_string();
            }
            let bin = p.join("blender");
            if bin.exists() {
                return bin.to_string_lossy().to_string();
            }
        }
        if p.is_file() && p.exists() {
            return p.to_string_lossy().to_string();
        }
        #[cfg(target_os = "windows")]
        {
            let candidates = [
                r"C:\Program Files\Blender Foundation\Blender 5.2\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 5.0\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 4.5\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 4.4\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 4.3\blender.exe",
                r"C:\Program Files\Blender Foundation\Blender 4.2\blender.exe",
            ];
            for cand in candidates {
                if std::path::Path::new(cand).exists() {
                    return cand.to_string();
                }
            }
            if let Ok(entries) = std::fs::read_dir(r"C:\Program Files\Blender Foundation") {
                for entry in entries.flatten() {
                    let exe = entry.path().join("blender.exe");
                    if exe.exists() {
                        return exe.to_string_lossy().to_string();
                    }
                }
            }
        }
        path_str.to_string()
    }

    pub fn resolve_harness_path() -> std::path::PathBuf {
        let direct = std::path::PathBuf::from("blender/harness.py");
        if direct.exists() {
            return direct;
        }
        if let Ok(mut current) = std::env::current_dir() {
            loop {
                let candidate = current.join("blender").join("harness.py");
                if candidate.exists() {
                    return candidate;
                }
                if !current.pop() {
                    break;
                }
            }
        }
        if let Ok(mut exe) = std::env::current_exe() {
            loop {
                let candidate = exe.join("blender").join("harness.py");
                if candidate.exists() {
                    return candidate;
                }
                if !exe.pop() {
                    break;
                }
            }
        }
        direct
    }
}
