//! Finite script grammar shared by inline execution and data-only uploads.
use crate::{
    digest::sha256_hex,
    policy::{PolicyEngine, safe_command},
};
use anyhow::{Context, Result, bail, ensure};
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interpreter {
    /// One literal safe inspection command or printf '%s\n' with literal arguments per line.
    Sh,
    /// One print(JSON string literal) per line. Imports, expressions and I/O are not admitted.
    Python3,
}

#[derive(Clone, Serialize)]
pub(crate) struct Receipt {
    pub interpreter: Interpreter,
    pub source_bytes: usize,
    pub source_sha256: String,
    pub transport: &'static str,
    pub file_created: bool,
}

pub(crate) fn sensitive_text(s: &str) -> bool {
    static CREDENTIALS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    CREDENTIALS.get_or_init(||regex::Regex::new(
        r#"(?i)-----BEGIN |(?:^|[^a-z0-9])(?:password|passwd|authorization|access[_-]?token|api[_-]?key|private[_-]?key|secret|token)["']?\s*[:=]|(?:^|\s)(?:ssh-rsa|ssh-ed25519|bearer)\s+"#
    ).expect("static credential hints")).is_match(s)
}

pub(crate) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn literal_words(line: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = None;
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if quoted == Some(c) {
            quoted = None;
            continue;
        }
        if quoted == Some('\'') {
            word.push(c);
            continue;
        }
        if c == '\\' {
            let escaped = chars.next().context("invalid script continuation")?;
            if quoted == Some('"') && !matches!(escaped, '\\' | '"' | '$' | '`') {
                word.push('\\');
            }
            word.push(escaped);
            started = true;
        } else if quoted.is_none() && matches!(c, '\'' | '"') {
            quoted = Some(c);
            started = true;
        } else if quoted.is_none() && c == ' ' {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            ensure!(
                !matches!(c, '$' | '`') && (quoted.is_some() || !";|&()<>*?[]{}~#".contains(c)),
                "unsupported_capability: script arguments must be literals"
            );
            word.push(c);
            started = true;
        }
    }
    ensure!(quoted.is_none(), "invalid script quoting");
    if started {
        words.push(word);
    }
    Ok(words)
}

fn sh_line(line: &str, policy: &PolicyEngine) -> Result<String> {
    let words = literal_words(line)?;
    let command = words.first().context("invalid script line")?;
    let decoded = words.join(" ");
    // Quoting or escaping parts of a command cannot hide it from an
    // anchored deny rule. The raw and reconstructed forms are checked too.
    policy.check_document(&decoded)?;
    ensure!(
        !sensitive_text(&decoded),
        "policy_rejected: sensitive literal"
    );
    if command == "printf" {
        ensure!(
            words.len() >= 3 && matches!(words[1].as_str(), "%s" | "%s\\n"),
            "unsupported_capability: printf requires a fixed %s or %s\\n format and literal data"
        );
    } else {
        ensure!(
            matches!(
                command.as_str(),
                "pwd"
                    | "whoami"
                    | "date"
                    | "hostname"
                    | "uname"
                    | "uptime"
                    | "id"
                    | "free"
                    | "df"
                    | "ps"
                    | "ss"
                    | "ip"
            ) && words
                .iter()
                .all(|w| !w.is_empty() && !w.chars().any(char::is_whitespace))
                && safe_command(&words.join(" ")),
            "unsupported_capability: use a supported literal inspection command"
        );
    }
    // Rebuild every argument. Never run the caller's original shell syntax.
    Ok(std::iter::once(command.clone())
        .chain(words[1..].iter().map(|w| quote(w)))
        .collect::<Vec<_>>()
        .join(" "))
}

pub(crate) fn compile(
    source: &str,
    interpreter: Interpreter,
    policy: &PolicyEngine,
) -> Result<String> {
    ensure!(
        !sensitive_text(source),
        "policy_rejected: sensitive script content"
    );
    let mut statements = Vec::new();
    for line in source.lines() {
        let line = line.trim_matches(' ');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        ensure!(statements.len() < 128, "script statement limit is 128");
        let statement = match interpreter {
            Interpreter::Sh => sh_line(line, policy)?,
            Interpreter::Python3 => {
                let Some(literal) = line
                    .strip_prefix("print(")
                    .and_then(|s| s.strip_suffix(')'))
                else {
                    bail!("unsupported_capability: Python only accepts print(JSON string literal)");
                };
                let text: String = serde_json::from_str(literal)
                    .map_err(|_| anyhow::anyhow!("invalid Python print literal"))?;
                ensure!(
                    !text.chars().any(|c| c.is_control() && c != '\n') && !sensitive_text(&text),
                    "policy_rejected: unsafe decoded script literal"
                );
                policy.check_document(&text)?;
                format!("print({})", serde_json::to_string(&text)?)
            }
        };
        statements.push(statement);
    }
    ensure!(!statements.is_empty(), "invalid empty script");
    let runner = match interpreter {
        Interpreter::Sh => "sh -eu -c",
        Interpreter::Python3 => "python3 -I -S -c",
    };
    Ok(format!(
        "{runner} {} mcp-{}",
        quote(&statements.join("; ")),
        sha256_hex(source)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compile_only_closed_literal_languages() {
        let policy = PolicyEngine::new(&Default::default()).unwrap();
        let compile = |s, i| super::compile(s, i, &policy);
        let line = r#"printf '%s\n' '中文 '"'"' " ; $ ( )'"#;
        assert!(compile(line, Interpreter::Sh).is_ok());
        for invalid in [
            "printf '%s' $(pwd)",
            "pwd; uname",
            "uname\nrm -rf /",
            "eval 'pwd'",
            "printf %s \\",
            "base64 -d",
            "sh -c 'pwd'",
            "printf %s hello > out",
            "printf %s `pwd`",
            "cat /dev/null",
        ] {
            assert!(compile(invalid, Interpreter::Sh).is_err(), "{invalid}");
        }
        assert!(compile(r#"print("中文\n\"'")"#, Interpreter::Python3).is_ok());
        for invalid in [
            "print(1+2)",
            "print('unsafe')",
            "print(\"x\");print(\"x\")",
            "import sys",
            "print(input())",
            r#"print("\u001b[2J")"#,
            r#"print("\u0070assword=fixture")"#,
        ] {
            assert!(compile(invalid, Interpreter::Python3).is_err());
        }
    }
    #[test]
    fn decoded_source_cannot_skip_anchored_denials() {
        let policy = PolicyEngine::new(&crate::config::PolicyConfig {
            custom_deny_patterns: vec!["^uname".into(), "blocked".into()],
            ..Default::default()
        })
        .unwrap();
        assert!(compile("'un'ame -s", Interpreter::Sh, &policy).is_err());
        assert!(compile(r#"print("\u0062locked")"#, Interpreter::Python3, &policy).is_err());
    }
}
