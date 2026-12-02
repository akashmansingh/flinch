//! Automatic Blender executable discovery and version verification.

use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlenderInstall {
    pub path: PathBuf,
    pub version_raw: String,
    pub major_minor: Option<(u32, u32)>,
}

/// Discover a Blender binary in deterministic priority order:
/// 1. Explicit path from `flinch.toml`
/// 2. `FLINCH_BLENDER_BIN` environment variable
/// 3. OS-specific standard installation directories & `PATH`
pub async fn discover_blender(
    configured_bin: Option<&Path>,
    pinned_version: Option<&str>,
) -> Result<BlenderInstall, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(p) = configured_bin {
        if !p.as_os_str().is_empty() {
            candidates.push(p.to_path_buf());
        }
    }

    if let Ok(env_bin) = std::env::var("FLINCH_BLENDER_BIN") {
        if !env_bin.trim().is_empty() {
            candidates.push(PathBuf::from(env_bin));
        }
    }

    candidates.extend(os_candidate_paths());

    let mut first_valid: Option<BlenderInstall> = None;
    let pinned_mm = pinned_version.and_then(parse_major_minor);

    for candidate in candidates {
        if !candidate.exists() && candidate.components().count() > 1 {
            continue;
        }
        if let Ok(install) = probe_blender(&candidate).await {
            if let (Some(want), Some(got)) = (pinned_mm, install.major_minor) {
                if want == got {
                    return Ok(install);
                }
            }
            if first_valid.is_none() {
                first_valid = Some(install);
            }
        }
    }

    first_valid.ok_or_else(|| {
        "Could not locate a working Blender executable. Set [blender].bin in flinch.toml or FLINCH_BLENDER_BIN.".to_string()
    })
}

async fn probe_blender(bin: &Path) -> Result<BlenderInstall, String> {
    let output = Command::new(bin)
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;

    if !output.status.success() {
        return Err(format!(
            "{} --version exited with {}",
            bin.display(),
            output.status
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("").trim().to_string();
    let major_minor = parse_major_minor(&first_line);

    Ok(BlenderInstall {
        path: bin.to_path_buf(),
        version_raw: first_line,
        major_minor,
    })
}

pub fn parse_major_minor(s: &str) -> Option<(u32, u32)> {
    // Handles "Blender 5.2.0", "5.2 LTS", "4.3.2"
    for token in s.split_whitespace() {
        let mut parts = token.split('.');
        if let (Some(maj), Some(min)) = (parts.next(), parts.next()) {
            if let (Ok(maj_n), Ok(min_n)) = (maj.parse::<u32>(), min.parse::<u32>()) {
                return Some((maj_n, min_n));
            }
        }
    }
    None
}

fn os_candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();

    #[cfg(target_os = "windows")]
    {
        out.push(PathBuf::from("blender.exe"));
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let root = PathBuf::from(pf).join("Blender Foundation");
            if let Ok(entries) = std::fs::read_dir(&root) {
                let mut dirs: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.is_dir())
                    .collect();
                // Sort descending so newest version (e.g. Blender 5.2) is checked first.
                dirs.sort();
                dirs.reverse();
                for dir in dirs {
                    out.push(dir.join("blender.exe"));
                }
            }
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            out.push(
                PathBuf::from(&local_app)
                    .join("Programs")
                    .join("Blender")
                    .join("blender.exe"),
            );
            out.push(
                PathBuf::from(&local_app)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join("blender.exe"),
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from(
            "/Applications/Blender.app/Contents/MacOS/Blender",
        ));
        if let Ok(home) = std::env::var("HOME") {
            out.push(PathBuf::from(home).join("Applications/Blender.app/Contents/MacOS/Blender"));
        }
        out.push(PathBuf::from("blender"));
    }

    #[cfg(target_os = "linux")]
    {
        out.push(PathBuf::from("blender"));
        out.push(PathBuf::from("/usr/bin/blender"));
        out.push(PathBuf::from("/usr/local/bin/blender"));
        out.push(PathBuf::from("/snap/bin/blender"));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::parse_major_minor;

    #[test]
    fn parses_blender_version_strings() {
        assert_eq!(parse_major_minor("Blender 5.2.0"), Some((5, 2)));
        assert_eq!(parse_major_minor("4.3 LTS"), Some((4, 3)));
        assert_eq!(parse_major_minor("unknown"), None);
    }
}
