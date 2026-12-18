//! Schema listing: tables, views, indexes, triggers, columns.

use serde::Serialize;

use crate::{DbError, Result, Viewer};

/// Most schema objects returned in one listing.
pub const MAX_SCHEMA_OBJECTS: usize = 1_000;

/// One object from `sqlite_master`.
#[derive(Clone, Debug, Serialize)]
pub struct SchemaObject {
    /// `table`, `view`, `index`, or `trigger`.
    pub kind: String,
    /// Object name.
    pub name: String,
    /// Owning table for indexes and triggers; the name itself
    /// for tables and views.
    pub table_name: String,
    /// Defining SQL, truncated to a preview; `None` for
    /// automatic indexes.
    pub sql: Option<String>,
    /// Whether `sql` was truncated.
    pub sql_truncated: bool,
}

/// The database schema, grouped for display.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Schema {
    /// Tables, excluding SQLite-internal tables.
    pub tables: Vec<SchemaObject>,
    /// Views.
    pub views: Vec<SchemaObject>,
    /// Indexes.
    pub indexes: Vec<SchemaObject>,
    /// Triggers.
    pub triggers: Vec<SchemaObject>,
    /// Whether the listing hit [`MAX_SCHEMA_OBJECTS`].
    pub truncated: bool,
}

/// One column of a table or view.
#[derive(Clone, Debug, Serialize)]
pub struct ColumnInfo {
    /// Column name.
    pub name: String,
    /// Declared type, possibly empty.
    pub declared_type: String,
    /// Whether the column forbids NULL.
    pub not_null: bool,
    /// Default value expression, if any.
    pub default_value: Option<String>,
    /// 1-based position within the primary key, or 0.
    pub primary_key_position: i64,
}

impl Viewer {
    /// Lists schema objects, capped at [`MAX_SCHEMA_OBJECTS`].
    ///
    /// # Errors
    ///
    /// Returns an error if the schema cannot be read, which is
    /// also how a corrupt file usually surfaces.
    pub fn schema(&self) -> Result<Schema> {
        let page = self.query_page(
            "SELECT type, name, tbl_name, sql FROM sqlite_master \
             WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY type, name",
            &[],
            0,
            MAX_SCHEMA_OBJECTS,
        )?;
        let mut schema = Schema {
            truncated: page.has_more || page.truncated,
            ..Schema::default()
        };
        for row in page.rows {
            let text = |index: usize| match &row[index] {
                crate::Cell::Text { value, .. } => Some(value.clone()),
                _ => None,
            };
            let (Some(kind), Some(name), Some(table_name)) = (text(0), text(1), text(2)) else {
                continue;
            };
            let (sql, sql_truncated) = match &row[3] {
                crate::Cell::Text {
                    value, truncated, ..
                } => (Some(value.clone()), *truncated),
                _ => (None, false),
            };
            let object = SchemaObject {
                kind: kind.clone(),
                name,
                table_name,
                sql,
                sql_truncated,
            };
            match kind.as_str() {
                "table" => schema.tables.push(object),
                "view" => schema.views.push(object),
                "index" => schema.indexes.push(object),
                "trigger" => schema.triggers.push(object),
                _ => {}
            }
        }
        Ok(schema)
    }

    /// Columns of one table or view. The name is bound as a
    /// parameter to the `pragma_table_info` table-valued
    /// function, never interpolated.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidRequest`] when no table or
    /// view has that name.
    pub fn columns(&self, table: &str) -> Result<Vec<ColumnInfo>> {
        let page = self.query_page(
            "SELECT name, type, \"notnull\", dflt_value, pk \
             FROM pragma_table_info(?1)",
            &[crate::Param::Text {
                value: table.to_owned(),
            }],
            0,
            crate::viewer::MAX_COLUMNS,
        )?;
        if page.rows.is_empty() {
            return Err(DbError::InvalidRequest(format!(
                "no table or view named {table}"
            )));
        }
        let mut columns = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            let text = |index: usize| match &row[index] {
                crate::Cell::Text { value, .. } => Some(value.clone()),
                _ => None,
            };
            let integer = |index: usize| match &row[index] {
                crate::Cell::Integer { value } => *value,
                _ => 0,
            };
            columns.push(ColumnInfo {
                name: text(0).unwrap_or_default(),
                declared_type: text(1).unwrap_or_default(),
                not_null: integer(2) != 0,
                default_value: text(3),
                primary_key_position: integer(4),
            });
        }
        Ok(columns)
    }
}

/// Quotes an identifier for interpolation into a statement.
/// Only used after the name was verified against the schema;
/// quoting is the second layer, not the first.
pub fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
