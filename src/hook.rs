use anyhow::{Context, Result, bail};
use std::fs;
use std::path::PathBuf;

// Data: the single marker used to recognize a hook file as ours, both to
// decide whether to skip backing it up (install) and whether it is safe to
// delete (remove). HOOK_CONTENT has always carried this exact text.
const CCMT_HOOK_MARKER: &str = "Installed by ccmt";

const HOOK_CONTENT: &str = r#"#!/bin/sh
# Installed by ccmt - AI commit message generator
# This hook generates a commit message using ccmt

# Only run for normal commits (not merge, squash, etc.)
case "$2" in
  merge|squash)
    exit 0
    ;;
esac

# Generate message and write to commit message file
MSG=$(ccmt --dry-run --no-confirm)
if [ $? -eq 0 ] && [ -n "$MSG" ]; then
    echo "$MSG" > "$1"
fi
"#;

fn hook_path() -> Result<PathBuf> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .output()
        .context("Failed to find git directory")?;

    if !output.status.success() {
        bail!("Not a git repository");
    }

    let git_dir = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(PathBuf::from(git_dir)
        .join("hooks")
        .join("prepare-commit-msg"))
}

pub fn install() -> Result<()> {
    let path = hook_path()?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    // Backup existing hook, unless it is already ours — otherwise a repeated
    // `hook install` would overwrite a genuine user backup with our own
    // previous hook content.
    if path.exists() {
        let existing = fs::read_to_string(&path).unwrap_or_default();
        if existing.contains(CCMT_HOOK_MARKER) {
            println!("Overwriting existing ccmt hook (not backed up)");
        } else {
            let backup = path.with_extension("msg.bak");
            fs::copy(&path, &backup).with_context(|| {
                format!("Failed to backup existing hook to {}", backup.display())
            })?;
            println!("Backed up existing hook to {}", backup.display());
        }
    }

    fs::write(&path, HOOK_CONTENT)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }

    println!("Installed prepare-commit-msg hook at {}", path.display());
    Ok(())
}

pub fn remove() -> Result<()> {
    let path = hook_path()?;

    if !path.exists() {
        println!("No hook found at {}", path.display());
        return Ok(());
    }

    // Check if it's our hook
    let content = fs::read_to_string(&path)?;
    if !content.contains(CCMT_HOOK_MARKER) {
        bail!(
            "Hook at {} was not installed by ccmt. Remove manually if intended.",
            path.display()
        );
    }

    fs::remove_file(&path)?;
    println!("Removed hook at {}", path.display());

    // Restore backup if exists
    let backup = path.with_extension("msg.bak");
    if backup.exists() {
        fs::rename(&backup, &path)?;
        println!("Restored previous hook from backup");
    }

    Ok(())
}
