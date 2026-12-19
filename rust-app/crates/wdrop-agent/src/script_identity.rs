use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

/// Normalizes interpreter binary names across macOS, Windows, and Linux
/// (e.g., `python3.12.exe` -> `python3`, `nodejs` -> `node`).
pub fn normalize_interpreter_name(raw_name: &str) -> String {
    let lower = raw_name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "nodejs" => "node".to_owned(),
        s if s.starts_with("python3.") => "python3".to_owned(),
        s if s.starts_with("python2.") => "python2".to_owned(),
        s => s.to_owned(),
    }
}

/// Returns true for transient wrapper shells / command launchers that should be
/// traversed when walking up the parent process chain to identify the MCP client.
pub fn is_process_launcher(raw_name: &str) -> bool {
    let lower = raw_name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    matches!(
        stem,
        "bash" | "sh" | "zsh" | "env" | "timeout" | "arch" | "cmd" | "powershell" | "pwsh"
    )
}

/// Returns true for shared language runtimes/interpreters that cannot hold a
/// single persistent binary grant unless a concrete script identity is verified.
pub fn is_shared_runtime_name(raw_name: &str) -> bool {
    let normalized = normalize_interpreter_name(raw_name);
    matches!(
        normalized.as_str(),
        "node"
            | "npm"
            | "npx"
            | "bun"
            | "bunx"
            | "deno"
            | "python"
            | "python2"
            | "python3"
            | "ruby"
            | "perl"
            | "php"
            | "java"
            | "dotnet"
            | "osascript"
            | "fish"
            | "bash"
            | "sh"
            | "zsh"
            | "dash"
            | "cmd"
            | "powershell"
            | "pwsh"
    )
}

/// Inspects an interpreter's argv, environment variables, and working directory
/// to extract a safe, canonical script path (`script:<interpreter>:<resolved>`).
/// Returns `None` if preload variables, inline code flags (`-e`/`-c`/`--require`),
/// or npm/npx wrapper scripts are present, falling back to session-only approval.
pub fn resolve_script_identity(
    interpreter: &str,
    argv: &[String],
    environment: &[(String, String)],
    current_cwd: Option<&Path>,
) -> Option<PathBuf> {
    let normalized = normalize_interpreter_name(interpreter);
    let (preload_vars, safe_options): (&[&str], &[&str]) = match normalized.as_str() {
        "node" => (&["NODE_OPTIONS", "NODE_PATH"], &[]),
        "python" | "python2" | "python3" => (
            &[
                "PYTHONPATH",
                "PYTHONHOME",
                "PYTHONUSERBASE",
                "PYTHONSTARTUP",
            ],
            &["-B", "-E", "-I", "-s", "-S", "-u"],
        ),
        "bun" => (&["BUN_OPTIONS"], &[]),
        "ruby" => (&["RUBYOPT", "RUBYLIB"], &[]),
        "perl" => (&["PERL5OPT", "PERL5LIB", "PERLLIB"], &[]),
        "php" => (&["PHPRC", "PHP_INI_SCAN_DIR"], &[]),
        _ => return None,
    };

    if argv.len() < 2 || argv[0].is_empty() {
        return None;
    }

    let mut blocked_env: HashSet<&str> = preload_vars.iter().copied().collect();
    blocked_env.insert("DYLD_INSERT_LIBRARIES");
    blocked_env.insert("LD_PRELOAD");

    let mut pwd_env: Option<&str> = None;
    for (key, value) in environment {
        if !value.is_empty()
            && blocked_env
                .iter()
                .any(|blocked| key.eq_ignore_ascii_case(blocked))
        {
            return None;
        }
        if key == "PWD" && !value.is_empty() {
            pwd_env = Some(value.as_str());
        }
    }

    let mut script_arg: Option<&str> = None;
    let mut options_ended = false;
    for arg in &argv[1..] {
        if script_arg.is_some() {
            break;
        }
        if arg.is_empty() {
            return None;
        }
        if !options_ended && arg == "--" {
            options_ended = true;
        } else if options_ended || !safe_options.contains(&arg.as_str()) {
            if arg.starts_with('-') {
                return None;
            }
            script_arg = Some(arg.as_str());
        }
    }
    let script_arg = script_arg?;
    let script_path = Path::new(script_arg);

    let candidate = if script_path.is_absolute() {
        script_path.to_path_buf()
    } else {
        if normalized == "bun" && !script_arg.contains(['/', '\\']) {
            return None;
        }
        let original = Path::new(pwd_env?);
        let current = current_cwd?;
        if !original.is_absolute() || !current.is_absolute() {
            return None;
        }
        let current = fs::canonicalize(current).ok()?;
        if fs::canonicalize(original).ok()? != current {
            return None;
        }
        current.join(script_path)
    };

    let resolved = fs::canonicalize(&candidate).ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() {
        return None;
    }
    if normalized == "node"
        && let Some(name) = resolved.file_name().and_then(|n| n.to_str())
        && matches!(name, "npm-cli.js" | "npx-cli.js")
    {
        return None;
    }
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_versioned_interpreters_and_identifies_runtimes() {
        assert_eq!(normalize_interpreter_name("python3.12"), "python3");
        assert_eq!(normalize_interpreter_name("Python3.11.exe"), "python3");
        assert_eq!(normalize_interpreter_name("nodejs.exe"), "node");
        assert!(is_shared_runtime_name("python3.12"));
        assert!(is_shared_runtime_name("fish"));
        assert!(is_process_launcher("pwsh.exe"));
        assert!(!is_shared_runtime_name("claude"));
    }

    #[test]
    fn relative_script_requires_matching_launch_and_current_directories() {
        let directory = tempfile::tempdir().unwrap();
        let current = directory.path();
        let script = current.join("agent.js");
        fs::write(&script, "").unwrap();
        let args = ["node".into(), "agent.js".into(), String::new()];
        let resolve = |environment: &[(String, String)]| {
            resolve_script_identity("node", &args, environment, Some(current))
        };
        assert_eq!(resolve(&[]), None);
        let pwd = |path: &Path| ("PWD".into(), path.to_string_lossy().into_owned());
        assert_eq!(resolve(&[pwd(current.parent().unwrap())]), None);
        assert_eq!(
            resolve(&[pwd(current)]),
            Some(script.canonicalize().unwrap())
        );
    }

    #[test]
    fn script_identity_resolves_symlinks_and_rejects_preloads_or_eval_flags() {
        let dir = tempfile::tempdir().unwrap();
        let real_script = dir.path().join("agent.py");
        fs::write(&real_script, "print('hi')\n").unwrap();

        let resolved = resolve_script_identity(
            "python3.12",
            &[
                "python3".into(),
                "-u".into(),
                real_script.to_string_lossy().into_owned(),
                "--port".into(),
                "9000".into(),
            ],
            &[],
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(resolved, fs::canonicalize(&real_script).unwrap());

        // Preload environment variable forces fallback to None (SessionOnly).
        assert!(
            resolve_script_identity(
                "python3",
                &["python3".into(), real_script.to_string_lossy().into_owned()],
                &[("PYTHONPATH".into(), "/tmp/ hijack".into())],
                Some(dir.path()),
            )
            .is_none()
        );

        // Eval / module flags (-c, -m, -e, --require) force fallback to None.
        assert!(
            resolve_script_identity(
                "python3",
                &["python3".into(), "-c".into(), "import os".into()],
                &[],
                Some(dir.path()),
            )
            .is_none()
        );
        assert!(
            resolve_script_identity(
                "node",
                &[
                    "node".into(),
                    "--require".into(),
                    "hook.js".into(),
                    real_script.to_string_lossy().into_owned()
                ],
                &[],
                Some(dir.path()),
            )
            .is_none()
        );

        // npm-cli.js / npx-cli.js are excluded for node.
        let npx_script = dir.path().join("npx-cli.js");
        fs::write(&npx_script, "").unwrap();
        assert!(
            resolve_script_identity(
                "node",
                &["node".into(), npx_script.to_string_lossy().into_owned()],
                &[],
                Some(dir.path()),
            )
            .is_none()
        );
    }
}
