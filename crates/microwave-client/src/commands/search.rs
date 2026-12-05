//! `mwc search` — Chef search.

use std::fmt::Write as _;

use clap::Args;
use serde_json::{json, Map, Value};

use crate::commands::{CliError, Session};
use crate::render;
use microwave_client_api::url::{encode_query, object_path};
use microwave_client_api::ApiClient;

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
    #[arg(short = 'b', long = "start", default_value_t = 0)]
    pub start: u32,

    /// The page size; all pages are fetched.
    #[arg(short = 'R', long = "rows", default_value_t = 1000)]
    pub rows: u32,

    /// Only return specific attributes: Label=path.with.dots,...
    #[arg(short = 'f', long = "filter-result")]
    pub filter_result: Option<String>,

    /// Show the run list.
    #[arg(short = 'r', long = "run-list", alias = "run_list")]
    pub run_list: bool,
}

pub async fn run(session: &Session, args: SearchArgs) -> Result<(), CliError> {
    let query = args
        .query
        .clone()
        .or(args.query_option.clone())
        .ok_or_else(|| CliError::Message("You must supply a search query".to_string()))?;

    let filter = match &args.filter_result {
        Some(filter) => Some(parse_filter(filter)?),
        None => None,
    };
    let (total, rows) = fetch_all(
        session.api().await?,
        &args.index,
        &query,
        args.start,
        args.rows,
        filter.as_ref(),
    )
    .await?;

    if args.id_only {
        for id in ids(&rows) {
            println!("{id}");
        }
        return Ok(());
    }

    if session.ui.format != crate::cli::OutputFormat::Summary {
        let value = json!({"total": total, "start": args.start, "rows": rows});
        print!("{}", render::output(session.ui.format, &value)?);
        return Ok(());
    }

    println!("{total} items found");
    for row in &rows {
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
                let _ = write!(line, "  run_list: {entries}");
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

/// Fetch every page of a search and return the total and all rows.
pub async fn fetch_all(
    api: &ApiClient,
    index: &str,
    query: &str,
    start: u32,
    page_rows: u32,
    filter: Option<&Value>,
) -> Result<(u64, Vec<Value>), CliError> {
    let mut page = fetch_page(api, index, query, start, page_rows, filter).await?;
    let mut total = page.get("total").and_then(Value::as_u64).unwrap_or(0);
    let mut rows = page
        .get("rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let row_count = u64::try_from(rows.len()).unwrap_or(u64::MAX);
    if row_count > total {
        total = row_count;
    }

    let mut offset = start + page_rows;
    while u64::from(offset) < total {
        page = fetch_page(api, index, query, offset, page_rows, filter).await?;
        let next = page
            .get("rows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if next.is_empty() {
            break;
        }
        rows.extend(next);
        offset += page_rows;
    }
    Ok((total, rows))
}

async fn fetch_page(
    api: &ApiClient,
    index: &str,
    query: &str,
    start: u32,
    page_rows: u32,
    filter: Option<&Value>,
) -> Result<Value, CliError> {
    let path = format!(
        "{}?q={}&start={start}&rows={page_rows}",
        object_path(&["search", index]),
        encode_query(query)
    );
    match filter {
        Some(body) => Ok(api.post_json(&path, body).await?),
        None => Ok(api.get_json(&path).await?),
    }
}

fn ids(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .map(|row| row.get("data").map_or_else(|| id_for(row), id_for))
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
