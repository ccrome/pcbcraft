//! Shared schema, parsing and atomic publication for multi-object property commands.
use crate::{CommandError, Project, Session};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// A bulk edit row with a stable identity and caller-facing label.
pub(crate) trait Row {
    /// Stable identity used to resolve the addressed object and refuse duplicate rows.
    type Id: Ord;

    /// Parse the row's identity, or `None` when its spelling is not canonical.
    fn identity(&self) -> Option<Self::Id>;

    /// The row's caller-facing object label, used in refusals.
    fn label(&self) -> &str;
}

/// Build an `edits` array schema with a required identity field and optional row properties.
pub(crate) fn edits_schema(max: usize, id: (&str, Value), fields: &[(&str, Value)]) -> Value {
    let mut properties = Map::new();
    properties.insert(id.0.to_owned(), id.1);
    for (name, schema) in fields {
        properties.insert((*name).to_owned(), schema.clone());
    }
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": max,
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [id.0],
            "properties": properties
        }
    })
}

/// Parse one to `max` edit rows, refusing explicit nulls outside `nullable` and unknown fields.
pub(crate) fn parse_edits<T: DeserializeOwned>(
    value: &Value,
    max: usize,
    nullable: &[&str],
    description: &'static str,
) -> Result<Vec<T>, &'static str> {
    let items = value.as_array().filter(|items| (1..=max).contains(&items.len())).ok_or("must list at least one edit within the supported limit")?;
    items
        .iter()
        .map(|item| {
            if let Some(object) = item.as_object()
                && object.iter().any(|(key, value)| value.is_null() && !nullable.contains(&key.as_str()))
            {
                return Err("rows take no null members; omit a member to keep it");
            }
            serde_json::from_value(item.clone()).map_err(|_| description)
        })
        .collect()
}

/// Reject rows that name the same object twice and report invalid identities early.
pub(crate) fn validate_rows<T: Row>(edits: &[T]) -> Result<(), CommandError> {
    let mut seen = BTreeSet::new();
    for edit in edits {
        let id = edit.identity().ok_or_else(|| CommandError::InvalidParams(format!("{}: invalid object ID", edit.label())))?;
        if !seen.insert(id) {
            return Err(CommandError::InvalidParams(format!("{}: name each object in one row only", edit.label())));
        }
    }
    Ok(())
}

/// Apply a bulk request atomically: validate the revision, parse and deduplicate rows, run the
/// caller's candidate edit once, then publish a changed project as one undo step.
pub(crate) fn apply_edits<T: Row + DeserializeOwned>(
    session: &mut Session,
    params: &Value,
    max: usize,
    nullable: &[&str],
    description: &'static str,
    edit: impl FnOnce(&Project, &[T], u64) -> Result<Option<Project>, CommandError>,
) -> Result<(), CommandError> {
    session.check_revision(params)?;
    let edits = parse_edits::<T>(&params["edits"], max, nullable, description)
        .map_err(|message| CommandError::InvalidParams(format!("`edits` {message}")))?;
    validate_rows(&edits)?;
    let project = session.open_project()?;
    let revision = session.revision();
    if let Some(next) = edit(project, &edits, revision)? {
        session.change(next)?;
    }
    Ok(())
}
