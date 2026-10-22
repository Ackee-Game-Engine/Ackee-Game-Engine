//! `gameplay.*` (Phase 54): the project's gameplay tags, and data tables read and written as
//! CSV.

use ackee_engine::gameplay::rules::tables::DataTable;
use ackee_engine::gameplay::rules::tags::{TAGS_FILE, TagRegistry};
use serde_json::json;

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "gameplay.tags",
        title: "List the gameplay tags",
        summary: "The tags the project declares in tags.ron, with their descriptions.",
        details: "Every declared tag (a tag's parents are declared with it) and its description. \
                  Empty when the project has no tags.ron, in which case every tag is allowed.",
        permission: Permission::Read,
        params: &[],
        result: "tags: [{tag, description}], and whether the project has a tags.ron.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "gameplay.table",
        title: "Read a data table",
        summary: "A *.table.ron's columns and rows, or the same as CSV.",
        details: "`path` is under the asset directory. With `csv`, the table as CSV: a header \
                  of `key` and the columns, a line a row, lossless.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "path",
                ParamType::Text,
                "The table, e.g. tables/weapons.table.ron",
            ),
            Param::optional("csv", ParamType::Bool, "Answer CSV instead of rows"),
        ],
        result: "columns and rows, or csv; and `row_type`: the struct the rows are, whether a \
                 loaded module reflects it, and how the columns differ from its fields.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "gameplay.table_import",
        title: "Write a data table from CSV",
        summary: "Replaces a *.table.ron's rows with CSV, checked cell by cell.",
        details: "The CSV's header names the columns (any order, `key` first); each cell must \
                  fit its column's type, and an error names the line and the column. The \
                  table's columns stay as they are.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Text,
                "The table, e.g. tables/weapons.table.ron",
            ),
            Param::required("csv", ParamType::Text, "The rows as CSV"),
        ],
        result: "how many rows it now has.",
        read_only: false,
        long_running: false,
    },
];

#[derive(Debug)]
pub struct GameplayTools {
    session: Shared,
}

impl GameplayTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for GameplayTools {
    fn area(&self) -> &'static str {
        "gameplay"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let session = self.session.borrow();
        match desc.name {
            "gameplay.tags" => tags(&session),
            "gameplay.table" => table(&session, args),
            "gameplay.table_import" => table_import(&session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn tags(session: &Session) -> Result<ToolOutput, ToolError> {
    let path = session.asset_root().join(TAGS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(ToolOutput::json(json!({ "declared": false, "tags": [] })));
    };
    let registry = TagRegistry::parse(&text).map_err(ToolError::new)?;
    let tags: Vec<_> = registry
        .tags()
        .map(|t| json!({ "tag": t, "description": registry.description(t) }))
        .collect();
    Ok(ToolOutput::json(json!({ "declared": true, "tags": tags })))
}

/// A table's path under the asset root, refused outside it.
fn table_path(session: &Session, args: &Args) -> Result<std::path::PathBuf, ToolError> {
    let path = args.text("path")?;
    if !path.ends_with(ackee_engine::gameplay::rules::tables::TABLE_SUFFIX)
        || path.contains("..")
        || std::path::Path::new(path).is_absolute()
    {
        return Err(ToolError::new(format!(
            "`{path}` is not a *.table.ron under the asset directory"
        )));
    }
    Ok(session.asset_root().join(path))
}

fn load(path: &std::path::Path) -> Result<DataTable, ToolError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
    DataTable::parse(&text).map_err(ToolError::new)
}

fn table(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let table = load(&table_path(session, args)?)?;
    if args.bool("csv", false)? {
        return Ok(ToolOutput::json(json!({ "csv": table.to_csv() })));
    }
    let columns: Vec<_> = table
        .columns
        .iter()
        .map(|c| json!({ "name": c.name, "type": format!("{:?}", c.ty) }))
        .collect();
    let rows: Vec<_> = table
        .rows
        .iter()
        .map(|(key, cells)| {
            let cells: Vec<_> = cells
                .iter()
                .map(|cell| serde_json::to_value(cell).unwrap_or_default())
                .collect();
            json!({ "key": key, "cells": cells })
        })
        .collect();
    Ok(ToolOutput::json(json!({
        "columns": columns,
        "rows": rows,
        "row_type": row_type(session, &table),
    })))
}

/// What the table says its rows are, and whether its columns are that struct's fields (Phase
/// 54c), as far as the loaded modules know it: `null` without a `row_type`.
fn row_type(session: &Session, table: &DataTable) -> serde_json::Value {
    let Some(name) = &table.row_type else {
        return serde_json::Value::Null;
    };
    let fields = session
        .editor()
        .world()
        .resource::<ackee_engine::script_host::ScriptHost>()
        .and_then(|host| host.table_row_fields(name));
    match fields {
        None => json!({ "name": name, "known": false, "problems": null }),
        Some(fields) => json!({
            "name": name,
            "known": true,
            "problems": table.check_row_type(&fields).err(),
        }),
    }
}

fn table_import(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = table_path(session, args)?;
    let old = load(&path)?;
    let mut table = DataTable::from_csv(args.text("csv")?, &old.columns).map_err(ToolError::new)?;
    table.row_type = old.row_type;
    std::fs::write(&path, table.to_ron())
        .map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
    Ok(ToolOutput::json(json!({ "rows": table.rows.len() })))
}
