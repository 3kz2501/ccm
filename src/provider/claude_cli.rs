use super::Provider;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::process::Command;

pub struct ClaudeCliProvider;

impl Provider for ClaudeCliProvider {
    fn generate(&self, prompt: &str, system: &str, model: &str) -> Result<String> {
        let mut cmd = Command::new("claude");
        cmd.env_remove("ANTHROPIC_API_KEY");
        cmd.args(["-p", prompt, "--output-format", "json", "--tools", ""]);

        if !system.is_empty() {
            cmd.args(["--system-prompt", system]);
        }

        if !model.is_empty() {
            cmd.args(["--model", model]);
        }

        let output = cmd
            .output()
            .context("Failed to run 'claude' CLI. Is it installed? Install with: npm install -g @anthropic-ai/claude-code")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if stderr.is_empty() { &stdout } else { &stderr };
            bail!("claude CLI failed: {}", detail);
        }

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        parse_cli_output(&stdout)
    }
}

// Data: subset of the `claude --output-format json` result object we rely on.
#[derive(Deserialize)]
struct CliJsonResult {
    #[serde(default)]
    subtype: String,
    #[serde(default)]
    is_error: bool,
    result: Option<String>,
}

// Calculation
/// Parse a `claude --output-format json` stdout payload into the commit
/// message text, rejecting any shape that does not represent a clean success
/// (the CLI's exit code and its `is_error` field are not guaranteed to agree).
fn parse_cli_output(stdout: &str) -> Result<String> {
    let parsed: CliJsonResult = match serde_json::from_str(stdout) {
        Ok(v) => v,
        Err(e) => {
            let snippet: String = stdout
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect();
            bail!("failed to parse claude CLI JSON output: {e} (output: {snippet})");
        }
    };

    if parsed.is_error {
        let raw_result = parsed.result.as_deref().unwrap_or("");
        let snippet: String = raw_result
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        let detail = if snippet.is_empty() {
            "<no result>"
        } else {
            &snippet
        };
        bail!(
            "claude CLI returned is_error=true (subtype: {}): {}",
            parsed.subtype,
            detail
        );
    }

    if parsed.subtype != "success" {
        bail!("claude CLI returned unexpected subtype: {}", parsed.subtype);
    }

    let result = parsed.result.as_deref().unwrap_or("").trim();
    if result.is_empty() {
        bail!("claude CLI returned an empty result");
    }

    Ok(result.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_success_result() {
        let stdout =
            r#"{"type":"result","subtype":"success","is_error":false,"result":"feat: add login"}"#;
        assert_eq!(parse_cli_output(stdout).unwrap(), "feat: add login");
    }

    #[test]
    fn rejects_error_max_turns_without_result() {
        let stdout = r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#;
        assert!(parse_cli_output(stdout).is_err());
    }

    #[test]
    fn rejects_is_error_true() {
        let stdout = r#"{"subtype":"success","is_error":true,"result":"ignored"}"#;
        assert!(parse_cli_output(stdout).is_err());
    }

    #[test]
    fn is_error_message_includes_result_detail() {
        let stdout = r#"{"is_error":true,"subtype":"success","result":"Failed to authenticate. API Error: 401 Unauthorized"}"#;
        let err = parse_cli_output(stdout).unwrap_err();
        assert!(err.to_string().contains("401"));
    }

    #[test]
    fn rejects_non_json_output() {
        assert!(parse_cli_output("not json at all").is_err());
    }

    #[test]
    fn rejects_empty_result() {
        let stdout = r#"{"subtype":"success","is_error":false,"result":"   "}"#;
        assert!(parse_cli_output(stdout).is_err());
    }

    #[test]
    fn rejects_missing_subtype_and_is_error() {
        let stdout = r#"{"result":"x"}"#;
        assert!(parse_cli_output(stdout).is_err());
    }
}
