//! Interactive prompts.

use std::io::Write;

use crate::commands::CliError;

/// Ask a question on stdout and read one line from stdin.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "use_defaults mirrors the --default flag; the question and its default stay separate"
)]
pub fn ask(question: &str, default: Option<&str>, use_defaults: bool) -> Result<String, CliError> {
    if use_defaults {
        if let Some(default) = default {
            return Ok(default.to_string());
        }
    }
    match default {
        Some(default) => print!("{question} [{default}] "),
        None => print!("{question} "),
    }
    std::io::stdout().flush().ok();
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|error| CliError::Message(format!("could not read the answer: {error}")))?;
    let answer = answer.trim();
    if answer.is_empty() {
        Ok(default.unwrap_or("").to_string())
    } else {
        Ok(answer.to_string())
    }
}
