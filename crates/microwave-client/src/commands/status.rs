//! `mwc status` — node check-in status.

use std::fmt::Write as _;

use chrono::Utc;
use clap::Args;
use serde_json::{json, Value};

use crate::commands::search::fetch_all;
use crate::commands::{emit, CliError, Session};

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The search query (defaults to *:*).
    pub query: Option<String>,

    /// Show each node's run list.
    #[arg(short = 'r', long = "run-list", alias = "run_list")]
    pub run_list: bool,

    /// Sort by last run time, newest first (the default is oldest first).
    #[arg(long = "sort-reverse")]
    pub sort_reverse: bool,

    /// Hide nodes that checked in during the last MINS minutes.
    #[arg(long = "hide-by-mins")]
    pub hide_by_mins: Option<u64>,
}

struct Row {
    name: String,
    environment: String,
    fqdn: String,
    ip: String,
    elapsed: Option<i64>,
    run_list: Vec<String>,
}

pub async fn run(session: &Session, args: StatusArgs) -> Result<(), CliError> {
    let mut query = args.query.clone().unwrap_or_else(|| "*:*".to_string());
    if let Some(environment) = &session.ui.environment {
        query = format!("{query} AND chef_environment:{environment}");
    }

    let (_, rows) = fetch_all(session.api().await?, "node", &query, 0, 1000, None).await?;
    let now = Utc::now().timestamp();
    let mut rows: Vec<Row> = rows.iter().map(|row| row_from(row, now)).collect();

    // Upstream sorts by last check-in ascending, so the stalest node is first.
    rows.sort_by(|left, right| {
        right
            .elapsed
            .unwrap_or(i64::MIN)
            .cmp(&left.elapsed.unwrap_or(i64::MIN))
    });
    if args.sort_reverse {
        rows.reverse();
    }
    if let Some(minutes) = args.hide_by_mins {
        let cutoff = i64::try_from(minutes.saturating_mul(60)).unwrap_or(i64::MAX);
        rows.retain(|row| match row.elapsed {
            Some(elapsed) => elapsed >= cutoff,
            None => true,
        });
    }

    if session.ui.format != crate::cli::OutputFormat::Summary {
        let values: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({
                    "name": row.name,
                    "chef_environment": row.environment,
                    "fqdn": row.fqdn,
                    "ipaddress": row.ip,
                    "elapsed_seconds": row.elapsed,
                    "run_list": row.run_list,
                })
            })
            .collect();
        return emit(session, &Value::Array(values), String::new());
    }

    for row in rows {
        let elapsed = match row.elapsed {
            Some(seconds) => format!("{} minutes {} seconds", seconds / 60, seconds % 60),
            None => "unknown".to_string(),
        };
        let mut line = format!(
            "{elapsed}  {}  {}  {}  {}",
            row.name, row.environment, row.fqdn, row.ip
        );
        if args.run_list && !row.run_list.is_empty() {
            let _ = write!(line, "  {}", row.run_list.join(", "));
        }
        println!("{line}");
    }
    Ok(())
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "Ohai check-in time is POSIX seconds; the saturating float-to-int cast is intended"
)]
fn row_from(row: &Value, now: i64) -> Row {
    let automatic = row.get("automatic");
    let string = |name: &str| -> String {
        automatic
            .and_then(|automatic| automatic.get(name))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let ohai_time = automatic
        .and_then(|automatic| automatic.get("ohai_time"))
        .and_then(Value::as_f64);
    Row {
        name: row
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        environment: row
            .get("chef_environment")
            .and_then(Value::as_str)
            .unwrap_or("_default")
            .to_string(),
        fqdn: string("fqdn"),
        ip: string("ipaddress"),
        elapsed: ohai_time.map(|time| now - time as i64),
        run_list: row
            .get("run_list")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}
