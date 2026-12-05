//! Concurrent per-host OpenSSH execution.

use std::io::{self, Write};
use std::process::Stdio;

use futures_util::future::join_all;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use super::{ssh_argv, ssh_binary, Host, SshSettings};

#[derive(Debug, Default)]
pub struct RunOutcome {
    pub status: i32,
    pub failed: usize,
}

pub async fn run(hosts: &[Host], settings: &SshSettings, command: &str) -> RunOutcome {
    let binary = ssh_binary();
    let width = hosts
        .iter()
        .map(|host| host.prefix.chars().count())
        .max()
        .unwrap_or(0);
    let concurrency = settings.concurrency.max(1);
    let mut outcome = RunOutcome::default();

    for chunk in hosts.chunks(concurrency) {
        let codes = join_all(
            chunk
                .iter()
                .map(|host| run_one(&binary, host, settings, command, width)),
        )
        .await;
        let mut chunk_failed = false;
        for code in codes {
            if code != 0 {
                outcome.failed += 1;
                chunk_failed = true;
            }
            outcome.status = outcome.status.max(code);
        }
        if settings.exit_on_error && chunk_failed {
            break;
        }
    }
    outcome
}

async fn run_one(
    binary: &str,
    host: &Host,
    settings: &SshSettings,
    command: &str,
    width: usize,
) -> i32 {
    let prefix = format!("{:<width$} ", host.prefix, width = width);
    let argv = ssh_argv(host, settings, command);
    let child = Command::new(binary)
        .args(&argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            eprintln!("{prefix}could not run {binary}: {error}");
            return 255;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        eprintln!("{prefix}ssh stdout is unavailable");
        return 255;
    };
    let Some(stderr) = child.stderr.take() else {
        eprintln!("{prefix}ssh stderr is unavailable");
        return 255;
    };
    let out_task = tokio::spawn(print_lines(stdout, prefix.clone(), Stream::Stdout));
    let err_task = tokio::spawn(print_lines(stderr, prefix, Stream::Stderr));
    let status = child
        .wait()
        .await
        .map_or(255, |status| status.code().unwrap_or(255));
    let _ = out_task.await;
    let _ = err_task.await;
    status
}

enum Stream {
    Stdout,
    Stderr,
}

async fn print_lines<R>(reader: R, prefix: String, stream: Stream)
where
    R: AsyncRead + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) => break,
            Ok(_) => {
                if matches!(stream, Stream::Stderr) {
                    let mut out = io::stderr();
                    let _ = out.write_all(prefix.as_bytes());
                    let _ = out.write_all(&buffer);
                    let _ = out.flush();
                } else {
                    let mut out = io::stdout();
                    let _ = out.write_all(prefix.as_bytes());
                    let _ = out.write_all(&buffer);
                    let _ = out.flush();
                }
            }
            Err(error) => {
                eprintln!("{prefix}could not read ssh output: {error}");
                break;
            }
        }
    }
}
