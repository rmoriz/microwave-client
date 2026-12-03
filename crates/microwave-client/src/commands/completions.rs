//! `mwc completions …` — shell completion scripts.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Args, CommandFactory};
use clap_complete::{generate, Generator, Shell};

use crate::cli::Cli;
use crate::commands::CliError;

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// The shell to emit a completion script for.
    #[arg(value_enum)]
    pub shell: Shell,

    /// Write the script into this directory instead of stdout.
    #[arg(short = 'o', long = "output", value_name = "DIR")]
    pub output: Option<PathBuf>,
}

pub fn run(args: &CompletionsArgs) -> Result<(), CliError> {
    let mut command = Cli::command();
    let mut script = Vec::new();
    generate(args.shell, &mut command, "mwc", &mut script);

    match &args.output {
        None => write_stdout(&script),
        Some(directory) => {
            fs::create_dir_all(directory).map_err(|error| {
                CliError::Message(format!("could not create {}: {error}", directory.display()))
            })?;
            let path = directory.join(args.shell.file_name("mwc"));
            fs::write(&path, &script).map_err(|error| {
                CliError::Message(format!("could not write {}: {error}", path.display()))
            })?;
            println!("Wrote {}", path.display());
            Ok(())
        }
    }
}

fn write_stdout(script: &[u8]) -> Result<(), CliError> {
    let mut stdout = io::stdout();
    match stdout.write_all(script).and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        // `mwc completions bash | head` is not an error.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(CliError::Message(format!(
            "could not write the completion script: {error}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use clap::CommandFactory;
    use clap_complete::{generate, Shell};

    use crate::cli::Cli;

    /// The checked-in completions are behavioral contracts: they must match
    /// the clap tree. Regenerate them with
    /// `mwc completions <shell> --output completions/<shell>` when this fails.
    #[test]
    fn checked_in_completions_match_the_command_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../completions");
        for (shell, relative) in [(Shell::Bash, "bash/mwc.bash"), (Shell::Zsh, "zsh/_mwc")] {
            let mut generated = Vec::new();
            generate(shell, &mut Cli::command(), "mwc", &mut generated);
            let committed = std::fs::read(root.join(relative))
                .unwrap_or_else(|error| panic!("completions/{relative} is missing: {error}"));
            assert_eq!(
                String::from_utf8(generated).expect("completions are UTF-8"),
                String::from_utf8(committed).expect("completions are UTF-8"),
                "completions/{relative} is stale; regenerate it with `mwc completions {} --output completions/{}`",
                shell_name(shell),
                shell_name(shell),
            );
        }
    }

    fn shell_name(shell: Shell) -> &'static str {
        match shell {
            Shell::Bash => "bash",
            Shell::Zsh => "zsh",
            Shell::Fish => "fish",
            Shell::Elvish => "elvish",
            Shell::PowerShell => "powershell",
            // `Shell` is non-exhaustive; clap_complete may add shells later.
            _ => "shell",
        }
    }
}
