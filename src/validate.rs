// Calculation
//! Shape validation for AI-generated commit messages: checks that the first
//! line is non-empty and within the length limit, and — when Conventional
//! Commits mode is enabled — that it matches `type(scope)!: description`.

const COMMIT_TYPES: [&str; 11] = [
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

/// Validate the shape of a generated commit message. Returns `Err` with a
/// human-readable reason when the message should be rejected and regenerated.
pub fn validate_message(message: &str, conventional: bool, emoji: bool) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("message is empty".to_string());
    }

    let first_line = match message.lines().next() {
        Some(line) if !line.trim().is_empty() => line,
        _ => return Err("message has no first line".to_string()),
    };

    let char_count = first_line.chars().count();
    if char_count > 72 {
        return Err(format!(
            "first line is {char_count} characters, which exceeds the 72-character limit"
        ));
    }

    if !conventional {
        return Ok(());
    }

    let line_to_check = if emoji {
        first_line
            .trim_start_matches(|c: char| !c.is_ascii())
            .trim_start()
    } else {
        first_line
    };

    if conventional_first_line_ok(line_to_check) {
        Ok(())
    } else {
        // Sanitize before embedding: this text is echoed via eprintln and
        // fed back into the retry prompt, so control characters (e.g. ANSI
        // escapes from a misbehaving model) must not pass through.
        let sanitized: String = line_to_check.chars().filter(|c| !c.is_control()).collect();
        Err(format!(
            "first line \"{sanitized}\" does not follow the Conventional Commits format (type(scope)!: description)"
        ))
    }
}

/// Check whether `line` matches `type(scope)!: description`, where `type`
/// must match one of [`COMMIT_TYPES`] case-insensitively and `scope`/`!` are
/// optional.
fn conventional_first_line_ok(line: &str) -> bool {
    let Some(colon_idx) = line.find(':') else {
        return false;
    };

    let before_colon = &line[..colon_idx];
    let description = line[colon_idx + 1..].trim();
    if description.is_empty() {
        return false;
    }

    let head = before_colon.strip_suffix('!').unwrap_or(before_colon);

    let type_str = if head.ends_with(')') {
        let Some(open_idx) = head.find('(') else {
            return false;
        };
        let scope = &head[open_idx + 1..head.len() - 1];
        if scope.is_empty() || scope.contains('(') || scope.contains(')') {
            return false;
        }
        &head[..open_idx]
    } else if head.contains('(') || head.contains(')') {
        return false;
    } else {
        head
    };

    COMMIT_TYPES
        .iter()
        .any(|t| type_str.eq_ignore_ascii_case(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_conventional_message() {
        assert!(validate_message("feat: add login", true, false).is_ok());
    }

    #[test]
    fn accepts_message_with_scope() {
        assert!(validate_message("feat(api): add login", true, false).is_ok());
    }

    #[test]
    fn accepts_breaking_change_marker() {
        assert!(validate_message("feat(api)!: change", true, false).is_ok());
        assert!(validate_message("feat!: change", true, false).is_ok());
    }

    #[test]
    fn rejects_unknown_type() {
        assert!(validate_message("foo: bar", true, false).is_err());
    }

    #[test]
    fn accepts_type_regardless_of_case() {
        assert!(validate_message("Fix: typo", true, false).is_ok());
    }

    #[test]
    fn rejects_missing_colon() {
        assert!(validate_message("add login", true, false).is_err());
    }

    #[test]
    fn rejects_empty_description() {
        assert!(validate_message("feat:", true, false).is_err());
        assert!(validate_message("feat:   ", true, false).is_err());
    }

    #[test]
    fn rejects_first_line_over_72_chars() {
        let long_line = "feat: this is a very long commit message title that definitely exceeds the seventy two character limit";
        assert!(validate_message(long_line, false, false).is_err());
    }

    #[test]
    fn accepts_first_line_of_exactly_72_chars() {
        let line = "a".repeat(72);
        assert!(validate_message(&line, false, false).is_ok());
    }

    #[test]
    fn rejects_first_line_of_73_chars() {
        let line = "a".repeat(73);
        assert!(validate_message(&line, false, false).is_err());
    }

    #[test]
    fn accepts_first_line_over_72_bytes_but_within_char_limit() {
        // 30 chars, 90 bytes: over the byte count, within the char limit.
        let line = "本".repeat(30);
        assert!(validate_message(&line, false, false).is_ok());
    }

    #[test]
    fn rejects_empty_string() {
        assert!(validate_message("", true, false).is_err());
        assert!(validate_message("   \n  ", true, false).is_err());
    }

    #[test]
    fn accepts_gitmoji_prefix_when_emoji_enabled() {
        assert!(validate_message("✨ feat: add login", true, true).is_ok());
    }

    #[test]
    fn rejects_gitmoji_prefix_when_emoji_disabled() {
        assert!(validate_message("✨ feat: add login", true, false).is_err());
    }

    #[test]
    fn accepts_free_form_message_when_not_conventional() {
        let sentence = "I need permission to run git diff before I can generate a message.";
        assert!(validate_message(sentence, false, false).is_ok());
    }

    #[test]
    fn rejects_conversational_sentence_under_conventional() {
        let sentence = "I need permission to run git diff before I can generate a message.";
        assert!(validate_message(sentence, true, false).is_err());
    }
}
