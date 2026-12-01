//! `mwk search` — Chef search.

use clap::Args;
use serde_json::{json, Map, Value};

use crate::api::url::{encode_query, object_path};
use crate::commands::{CliError, Session};
use crate::render;

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// The index to search (node, role, client, environment, ...).
    pub index: String,

    /// The search query.
    pub query: Option<String>,

    /// The search query (alternative to the positional argument).
    #[arg(short = 'q', long = "query")]
    pub query_option: Option<String>,

    /// Show only the IDs.
    #[arg(short = 'i', long = "id-only")]
    pub id_only: bool,

    /// The result offset.
    #[arg(long = "start", default_value_t = 0)]
    pub start: u32,

    /// The number of results to return.
    #[arg(long = "rows", default_value_t = 1000)]
    pub rows: u32,

    /// Only return specific attributes: Label=path.with.dots,...
    #[arg(short = 'f', long = "filter-result")]
    pub filter_result: Option<String>,

    /// Show the run list.
    #[arg(long = "run_list")]
    pub run_list: bool,
}

pub async fn run(session: &Session, args: SearchArgs) -> Result<(), CliError> {
    let query = args
        .query
        .clone()
        .or(args.query_option.clone())
        .ok_or_else(|| CliError::Message("You must supply a search query".to_string()))?;

    let base = format!(
        "{}?q={}&start={}&rows={}",
        object_path(&["search", &args.index]),
        encode_query(&query),
        args.start,
        args.rows
    );

    let raw = match &args.filter_result {
        Some(filter) => {
            let body = parse_filter(filter)?;
            session.api().await?.post_json(&base, &body).await?
        }
        None => session.api().await?.get_json(&base).await?,
    };

    if args.id_only {
        for id in ids(&raw) {
            println!("{id}");
        }
        return Ok(());
    }

    if session.ui.format != crate::cli::OutputFormat::Summary {
        print!("{}", render::output(session.ui.format, &raw)?);
        return Ok(());
    }

    let total = raw.get("total").and_then(Value::as_u64).unwrap_or(0);
    println!("{total} items found");
    for row in rows(&raw) {
        let mut line = id_for(row);
        if args.run_list {
            if let Some(run_list) = row
                .get("run_list")
                .or_else(|| row.get("data").and_then(|data| data.get("run_list")))
                .and_then(Value::as_array)
            {
                let entries = run_list
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                line.push_str(&format!("  run_list: {entries}"));
            }
        }
        println!("{line}");
    }
    Ok(())
}

fn parse_filter(filter: &str) -> Result<Value, CliError> {
    let mut body = Map::new();
    for part in filter.split(',') {
        let Some((label, path)) = part.split_once('=') else {
            return Err(CliError::Message(format!(
                "--filter-result expects Label=path.with.dots, got {part:?}"
            )));
        };
        let segments: Vec<Value> = path
            .split('.')
            .map(|segment| Value::String(segment.to_string()))
            .collect();
        body.insert(label.trim().to_string(), Value::Array(segments));
    }
    if body.is_empty() {
        return Err(CliError::Message(
            "--filter-result needs at least one Label=path entry".to_string(),
        ));
    }
    Ok(json!(body))
}

fn rows(raw: &Value) -> &[Value] {
    raw.get("rows")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn ids(raw: &Value) -> Vec<String> {
    rows(raw)
        .iter()
        .map(|row| row.get("data").map(id_for).unwrap_or_else(|| id_for(row)))
        .collect()
}

fn id_for(row: &Value) -> String {
    row.get("name")
        .or_else(|| row.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            row.get("url")
                .and_then(Value::as_str)
                .and_then(|url| url.rsplit('/').next())
                .map(str::to_string)
        })
        .unwrap_or_default()
}
