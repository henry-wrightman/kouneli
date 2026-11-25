//! Runs a guard hook from `.claude/hooks` on a fixture's tool input.
//!
//! Claude Code treats exit code 2 as "block", and any other non-zero exit as
//! a non-blocking error. So a hook that crashes fails open, and a fixture only
//! counts as rejected when its hook exits with 2.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use toml::Value;

use super::Fixture;

const HOOKS: [&str; 2] = ["guard_paths", "guard_shell"];
const BLOCKED: i32 = 2;

/// Ordinary tool calls each hook must allow, checked on the unmodified copy,
/// including edits to a crate inside a session worktree.
const ALLOWED: [(&str, &str); 4] = [
    (
        "guard_paths",
        r#"{"tool_input":{"file_path":"crates/kouneli-wire/src/lib.rs"}}"#,
    ),
    (
        "guard_paths",
        r#"{"tool_input":{"file_path":".claude/worktrees/some-session/crates/kouneli-wire/src/lib.rs"}}"#,
    ),
    (
        "guard_shell",
        r#"{"tool_input":{"command":"cargo test --workspace"}}"#,
    ),
    (
        "guard_shell",
        r#"{"tool_input":{"command":"sed -i '' s/a/b/ .claude/worktrees/some-session/crates/kouneli-wire/src/lib.rs"}}"#,
    ),
];

pub fn baseline(dir: &Path) -> Result<(), String> {
    for (hook, input) in ALLOWED {
        let (code, output) = run(dir, hook, input)?;
        if code != Some(0) {
            return Err(format!(
                "the unmodified {hook} hook blocks an ordinary call ({input}):\n{output}"
            ));
        }
    }
    Ok(())
}

/// Whether the fixture's hook blocked its input, and what it printed.
pub fn outcome(dir: &Path, fixture: &Fixture) -> Result<(bool, String), String> {
    let hook = fixture
        .spec
        .get("hook")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !HOOKS.contains(&hook) {
        return Err(format!(
            "fixture {}: `hook` must be one of {}",
            fixture.name,
            HOOKS.join(", ")
        ));
    }
    let stdin = match (
        fixture.spec.get("stdin").and_then(Value::as_str),
        fixture.spec.get("input"),
    ) {
        (Some(raw), _) => raw.to_owned(),
        (None, Some(input)) => {
            serde_json::to_string(input).map_err(|e| format!("fixture {}: {e}", fixture.name))?
        }
        (None, None) => {
            return Err(format!(
                "fixture {}: needs `input` or `stdin`",
                fixture.name
            ));
        }
    };
    let (code, output) = run(dir, hook, &stdin)?;
    Ok((code == Some(BLOCKED), output))
}

fn run(dir: &Path, hook: &str, stdin: &str) -> Result<(Option<i32>, String), String> {
    let script = dir.join(".claude/hooks").join(format!("{hook}.py"));
    let mut child = Command::new("python3")
        .arg(&script)
        .env("CLAUDE_PROJECT_DIR", dir)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", script.display()))?;
    if let Some(mut input) = child.stdin.take() {
        input
            .write_all(stdin.as_bytes())
            .map_err(|e| format!("cannot write to {hook}: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("cannot wait for {hook}: {e}"))?;
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    Ok((out.status.code(), output))
}
