mod cli;
mod config;
mod format;
mod git;
mod hook;
mod prompt;
mod provider;
mod validate;

use anyhow::{Result, bail};
use clap::Parser;
use cli::{Cli, Commands, ConfigAction, HookAction};
use colored::Colorize;
use dialoguer::{Input, Select};
use provider::Provider;
use std::io::ErrorKind;

/// Maximum number of generation attempts before giving up when the provider
/// keeps failing or the model keeps producing shape-invalid output.
const MAX_GENERATION_ATTEMPTS: usize = 3;

fn main() {
    if let Err(e) = run() {
        eprintln!("{} {e:#}", "error:".red().bold());
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    // Handle subcommands
    if let Some(cmd) = &cli.command {
        return match cmd {
            Commands::Config { action } => match action {
                ConfigAction::Init => config::init_config(),
                ConfigAction::Show => config::show_config(
                    cli.provider.as_deref(),
                    cli.model.as_deref(),
                    cli.language.as_deref(),
                ),
            },
            Commands::Hook { action } => match action {
                HookAction::Install => hook::install(),
                HookAction::Remove => hook::remove(),
            },
        };
    }

    // Main commit flow
    if !git::is_git_repo() {
        bail!("Not a git repository. Run this from inside a git repo.");
    }

    let cfg = config::load_config(
        cli.provider.as_deref(),
        cli.model.as_deref(),
        cli.language.as_deref(),
    )?;

    // Auto-stage if configured
    if cfg.commit.auto_stage {
        git::git_stage_all()?;
    }

    // Get diff
    let diff = git::git_diff_staged()?;
    if diff.is_empty() {
        // Try unstaged diff as fallback info
        let unstaged = git::git_diff_all()?;
        if unstaged.is_empty() {
            bail!("No changes to commit. Stage changes with 'git add' first.");
        }
        bail!(
            "No staged changes. Stage changes with 'git add' first, or set auto_stage = true in config."
        );
    }

    let status = git::git_status().unwrap_or_default();

    // Resolve API key from config or env
    let api_key = if cfg.auth.api_key.is_empty() {
        std::env::var("ANTHROPIC_API_KEY").unwrap_or_default()
    } else {
        cfg.auth.api_key.clone()
    };

    let provider = provider::create_provider(&cfg.auth.provider, &api_key)?;

    let system_prompt = prompt::build_system_prompt(&cfg);
    let user_prompt = prompt::build_user_prompt(
        &diff,
        &status,
        cli.message.as_deref(),
        cfg.prompt.max_diff_length,
    );

    // Generate initial message
    eprintln!("{}", "Generating commit message...".dimmed());
    let mut message = generate_validated(
        provider.as_ref(),
        &user_prompt,
        &system_prompt,
        &cfg.auth.model,
        cfg.commit.conventional,
        cfg.commit.emoji,
    )?;

    // Dry-run mode
    if cli.dry_run {
        println!("{message}");
        return Ok(());
    }

    // Confirmation loop
    let should_confirm = cfg.commit.confirm && !cli.no_confirm;

    if should_confirm {
        loop {
            // Display message
            eprintln!();
            eprintln!("{}", "Generated commit message:".bold());
            eprintln!("{}", "─".repeat(40).dimmed());
            eprintln!("{message}");
            eprintln!("{}", "─".repeat(40).dimmed());
            eprintln!();

            let choices = &[
                "Yes - commit with this message",
                "Edit - revise the message",
                "No - cancel",
            ];
            let selection = Select::new()
                .with_prompt("Commit with this message?")
                .items(choices)
                .default(0)
                .interact_opt()?;

            match selection {
                Some(0) => break, // Yes
                Some(1) => {
                    // Edit
                    let instruction: String = Input::new()
                        .with_prompt("Describe what to change")
                        .interact_text()?;

                    let edit_prompt = prompt::build_edit_prompt(
                        &diff,
                        &status,
                        &message,
                        &instruction,
                        cli.message.as_deref(),
                        cfg.prompt.max_diff_length,
                    );

                    eprintln!("{}", "Regenerating...".dimmed());
                    message = generate_validated(
                        provider.as_ref(),
                        &edit_prompt,
                        &system_prompt,
                        &cfg.auth.model,
                        cfg.commit.conventional,
                        cfg.commit.emoji,
                    )?;
                }
                Some(2) | None => {
                    // No or Ctrl+C
                    eprintln!("{}", "Cancelled.".yellow());
                    return Ok(());
                }
                _ => unreachable!(),
            }
        }
    }

    // Commit
    git::git_commit(&message)?;
    eprintln!(
        "{} {}",
        "Committed:".green().bold(),
        message.lines().next().unwrap_or("")
    );

    // Auto-push
    let should_push = cfg.commit.auto_push || cli.push;
    if should_push {
        eprintln!("{}", "Pushing...".dimmed());
        git::git_push()?;
        eprintln!("{}", "Pushed.".green());
    }

    Ok(())
}

// Action
/// Generate a commit message, retrying on provider errors and on messages
/// that fail shape validation. A provider error retries with the prompt
/// unchanged; a validation failure retries with a corrective prompt built
/// from the original `base_prompt` (corrective text never accumulates).
fn generate_validated(
    provider: &dyn Provider,
    base_prompt: &str,
    system_prompt: &str,
    model: &str,
    conventional: bool,
    emoji: bool,
) -> Result<String> {
    let mut current_prompt = base_prompt.to_string();

    for attempt in 1..=MAX_GENERATION_ATTEMPTS {
        let remaining_attempts = MAX_GENERATION_ATTEMPTS - attempt;

        let raw = match provider.generate(&current_prompt, system_prompt, model) {
            Ok(raw) => raw,
            Err(e) => {
                // Binary-missing / non-executable is deterministic: retrying
                // only delays the same failure by minutes. Other provider
                // errors (network, 5xx) remain retryable below.
                let is_spawn_failure = e.chain().any(|cause| {
                    cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                        matches!(io.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied)
                    })
                });
                if is_spawn_failure {
                    return Err(e);
                }

                if remaining_attempts == 0 {
                    return Err(e.context(format!(
                        "generation failed after {MAX_GENERATION_ATTEMPTS} attempts"
                    )));
                }
                eprintln!(
                    "{}",
                    format!(
                        "Provider error on attempt {attempt}/{MAX_GENERATION_ATTEMPTS}, retrying..."
                    )
                    .dimmed()
                );
                continue;
            }
        };

        let message = format::format_message(&raw);

        match validate::validate_message(&message, conventional, emoji) {
            Ok(()) => return Ok(message),
            Err(reason) => {
                if remaining_attempts == 0 {
                    bail!(
                        "generated message failed validation after {MAX_GENERATION_ATTEMPTS} attempts: {reason}"
                    );
                }
                eprintln!(
                    "{}",
                    format!(
                        "Generated message rejected on attempt {attempt}/{MAX_GENERATION_ATTEMPTS} ({reason}), retrying..."
                    )
                    .dimmed()
                );
                current_prompt = prompt::build_retry_prompt(base_prompt, &reason);
            }
        }
    }

    unreachable!("the final attempt always returns or bails above")
}
