//! `mwk status` — node check-in status.

use chrono::Utc;
use clap::Args;
use serde_json::Value;

use crate::api::url::{encode_query, object_path};
use crate::commands::{CliError, Session};

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The search query (defaults to *:*).
    pub query: Option<String>,

    /// Show each node's run list.
    #[arg(long = "run_list")]
    pub run_list: bool,

    /// Reverse the sort order.
    #[arg(long = "sort-reverse")]
    pub sort_reverse: bool,

    /// Hide nodes that have not checked in for this many minutes.
    #[arg(long = "hide-by-mins")]
    pub hide_by_mins: Option<u64>,
}

struct Row {
    name: String,
    environment: String,
    fqdn: String,
    ip: String,
    elapsed: Option<i64>,
    run_list: String,
}

pub async fn run(session: &Session, args: StatusArgs) -> Result<(), CliError> {
    let query = args.query.clone().unwrap_or_else(|| "*:*".to_string());
    let path = format!(
        "{}?q={}&rows=1000",
        object_path(&["search", "node"]),
        encode_query(&query)
    );
    let raw = session.api().await?.get_json(&path).await?;
    let now = Utc::now().timestamp();
    let mut rows: Vec<Row> = raw
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().map(|row| row_from(row, now)).collect())
        .unwrap_or_default();

    rows.sort_by_key(|row| row.elapsed.unwrap_or(i64::MAX));
    if args.sort_reverse {
        rows.reverse();
    }

    for row in rows {
        if let (Some(hide), Some(elapsed)) = (args.hide_by_mins, row.elapsed) {
            if elapsed > (hide * 60) as i64 {
                continue;
            }
        }
        let elapsed = match row.elapsed {
            Some(seconds) => format!("{} minutes {} seconds", seconds / 60, seconds % 60),
            None => "unknown".to_string(),
        };
        let mut line = format!(
            "{elapsed}  {}  {}  {}  {}",
            row.name, row.environment, row.fqdn, row.ip
        );
        if args.run_list && !row.run_list.is_empty() {
            line.push_str(&format!("  {}", row.run_list));
        }
        println!("{line}");
    }
    Ok(())
}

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
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
    }
}
