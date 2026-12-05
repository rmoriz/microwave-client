//! Shared edit and create flows.

use serde_json::Value;

use crate::commands::{print_value, CliError, Session};
use crate::editor::{self, EditOptions};
use microwave_client_api::url::object_path;

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "abort_on_disable mirrors one EditOptions flag every edit call site must decide"
)]
pub async fn edit_existing(
    session: &Session,
    segments: &[&str],
    kind: &str,
    name: &str,
    abort_on_disable: bool,
) -> Result<(), CliError> {
    let path = object_path(segments);
    let api = session.api().await?;
    let current = api.get_json(&path).await?;
    let outcome = editor::edit(
        &current,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable,
        },
    )?;

    if outcome.changed {
        api.put_json(&path, &outcome.value).await?;
        println!("Saved {kind}[{name}]");
    } else {
        println!("Object unchanged, not saving");
    }
    if session.ui.print_after {
        print_value(session, &outcome.value)?;
    }
    Ok(())
}

pub async fn create(
    session: &Session,
    collection: &str,
    kind: &str,
    name: &str,
    base: Value,
) -> Result<(), CliError> {
    let outcome = editor::edit(
        &base,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;
    session
        .api()
        .await?
        .post_json(collection, &outcome.value)
        .await?;
    println!("Created {kind}[{name}]");
    if session.ui.print_after {
        print_value(session, &outcome.value)?;
    }
    Ok(())
}
