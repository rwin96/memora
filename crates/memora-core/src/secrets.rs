//! Best-effort detection of secrets in copied text.
//!
//! This is a safety net, not a guarantee: it recognises a few well-known
//! credential formats so they are not persisted. It never sees images.

use std::sync::LazyLock;

use regex::Regex;

static PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("private key", r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----"),
        ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
        (
            "GitHub token",
            r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,})\b",
        ),
        ("GitLab token", r"\bglpat-[A-Za-z0-9_-]{20,}"),
        ("Slack token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}"),
        ("API secret key", r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{32,}"),
        ("Stripe key", r"\b[rs]k_live_[A-Za-z0-9]{20,}"),
        ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
        (
            "JSON Web Token",
            r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
        ),
    ]
    .into_iter()
    .map(|(name, re)| (name, Regex::new(re).expect("valid secret pattern")))
    .collect()
});

/// Returns the kind of secret found in `text`, if any.
pub fn detect(text: &str) -> Option<&'static str> {
    PATTERNS
        .iter()
        .find(|(_, re)| re.is_match(text))
        .map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_credentials() {
        for (text, kind) in [
            (
                "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Blbn...",
                "private key",
            ),
            ("-----BEGIN PRIVATE KEY-----", "private key"),
            ("aws AKIAIOSFODNN7EXAMPLE here", "AWS access key"),
            ("ghp_abcdefghijklmnopqrstuvwxyzABCDEFGHIJ", "GitHub token"),
            ("token=glpat-abcdefghij0123456789", "GitLab token"),
            ("xoxb-123456789012-abcdefgh", "Slack token"),
            (
                "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
                "API secret key",
            ),
            ("AIzaSyA-abcdefghijklmnopqrstuvwxyz01234", "Google API key"),
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                "JSON Web Token",
            ),
        ] {
            assert_eq!(detect(text), Some(kind), "{text}");
        }
    }

    #[test]
    fn ordinary_text_is_not_flagged() {
        for text in [
            "kubectl get pods -n production",
            "https://github.com/memora/memora/issues/42",
            "سلام دنیا",
            "skip-this-task and ask about the AKIA prefix",
            "The task-list has 32 items",
        ] {
            assert_eq!(detect(text), None, "{text}");
        }
    }
}
