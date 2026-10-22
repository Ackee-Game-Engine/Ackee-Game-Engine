//! Data tables (Phase 54c): typed rows of a game's numbers — weapons, enemies, loot — as a
//! cooked asset, `*.table.ron`, edited as a grid, imported from and exported to CSV, checked by
//! the cook and read from every gameplay language.
//!
//! A table names its columns and their types; each row is a key and one value a column. The
//! CSV form is a header (`key` then the column names) and a line a row, and converting either
//! way loses nothing: floats are written in Rust's shortest round-tripping form and text is
//! quoted where it has to be.

use serde::{Deserialize, Serialize};

/// The suffix of a table file.
pub const TABLE_SUFFIX: &str = ".table.ron";

/// A column's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnType {
    Int,
    Float,
    Bool,
    Text,
    /// A path under the asset directory: text the cook checks exists.
    Asset,
}

impl ColumnType {
    /// Whether a column of this type holds a field of type `field`: the same type, or an asset
    /// column for a text field (a path is text).
    pub fn holds(self, field: Self) -> bool {
        self == field || (self == Self::Asset && field == Self::Text)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Float => "Float",
            Self::Bool => "Bool",
            Self::Text => "Text",
            Self::Asset => "Asset",
        }
    }
}

/// One cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Cell {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
}

impl Cell {
    fn fits(&self, ty: ColumnType) -> bool {
        matches!(
            (self, ty),
            (Self::Int(_), ColumnType::Int)
                | (Self::Float(_), ColumnType::Float)
                | (Self::Bool(_), ColumnType::Bool)
                | (Self::Text(_), ColumnType::Text | ColumnType::Asset)
        )
    }

    /// The cell as a number, where it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            Self::Bool(v) => Some(f64::from(u8::from(*v))),
            Self::Text(_) => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    fn to_csv(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Float(v) => format!("{v:?}"),
            Self::Bool(v) => v.to_string(),
            Self::Text(t) => quote(t),
        }
    }

    fn from_csv(text: &str, ty: ColumnType) -> Result<Self, String> {
        match ty {
            ColumnType::Int => text
                .trim()
                .parse()
                .map(Self::Int)
                .map_err(|_| format!("`{text}` is not an Int")),
            ColumnType::Float => text
                .trim()
                .parse()
                .map(Self::Float)
                .map_err(|_| format!("`{text}` is not a Float")),
            ColumnType::Bool => match text.trim() {
                "true" => Ok(Self::Bool(true)),
                "false" => Ok(Self::Bool(false)),
                other => Err(format!("`{other}` is not a Bool (true or false)")),
            },
            ColumnType::Text | ColumnType::Asset => Ok(Self::Text(text.to_owned())),
        }
    }
}

fn quote(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) || text.starts_with(' ') || text.ends_with(' ') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// Splits CSV text into records of fields, honouring quotes (which may hold commas, quotes as
/// `""` and line breaks). Each record carries the line it starts on.
fn records(text: &str) -> Result<Vec<(usize, Vec<String>)>, String> {
    let mut out = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut line = 1;
    let mut start = 1;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => fields.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                fields.push(std::mem::take(&mut field));
                out.push((start, std::mem::take(&mut fields)));
                line += 1;
                start = line;
                any = false;
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err(format!("line {start}: a quote is not closed"));
    }
    if any {
        fields.push(field);
        out.push((start, fields));
    }
    Ok(out)
}

/// A column: its name and type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: ColumnType,
}

/// `*.table.ron`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DataTable {
    /// The reflected struct a row is, by name (`game.Weapon`), for the editor and the SDKs;
    /// the columns are what is checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_type: Option<String>,
    pub columns: Vec<Column>,
    /// Each row: its key, and one cell a column.
    pub rows: Vec<(String, Vec<Cell>)>,
}

impl DataTable {
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        table.validate()?;
        Ok(table)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a table serializes")
    }

    /// Checks the table: columns named once, keys unique, and every row with a cell of the
    /// right type for every column. An error names the row (its place, counting the header of
    /// a CSV as line 1) and the column.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for column in &self.columns {
            if column.name == "key" || !seen.insert(column.name.as_str()) {
                return Err(format!("the column `{}` is named twice", column.name));
            }
        }
        let mut keys = std::collections::BTreeSet::new();
        for (i, (key, cells)) in self.rows.iter().enumerate() {
            let line = i + 2;
            if !keys.insert(key.as_str()) {
                return Err(format!("line {line}: the key `{key}` is used twice"));
            }
            if cells.len() != self.columns.len() {
                return Err(format!(
                    "line {line} (`{key}`): {} cells for {} columns",
                    cells.len(),
                    self.columns.len()
                ));
            }
            for (cell, column) in cells.iter().zip(&self.columns) {
                if !cell.fits(column.ty) {
                    return Err(format!(
                        "line {line} (`{key}`), column `{}`: {cell:?} is not {}",
                        column.name,
                        column.ty.name()
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks the columns against the fields of the reflected struct `row_type` names: every
    /// column is a field of the column's type, and every field has a column. `fields` are the
    /// struct's, each with the column type that holds it (`None` for a type no column holds).
    /// An error lists every difference.
    pub fn check_row_type(&self, fields: &[(String, Option<ColumnType>)]) -> Result<(), String> {
        let name = self.row_type.as_deref().unwrap_or("the row type");
        let mut problems = Vec::new();
        for column in &self.columns {
            match fields.iter().find(|(field, _)| *field == column.name) {
                None => problems.push(format!(
                    "the column `{}` is not a field of `{name}`",
                    column.name
                )),
                Some((_, None)) => problems.push(format!(
                    "the field `{}` of `{name}` is of a type no column holds",
                    column.name
                )),
                Some((_, Some(ty))) if !column.ty.holds(*ty) => problems.push(format!(
                    "the column `{}` is {}, and the field of `{name}` is {}",
                    column.name,
                    column.ty.name(),
                    ty.name()
                )),
                Some(_) => {}
            }
        }
        for (field, _) in fields {
            if self.column(field).is_none() {
                problems.push(format!("the field `{field}` of `{name}` has no column"));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }

    /// The column's index.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    /// The row's index.
    pub fn row(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|(k, _)| k == key)
    }

    /// One cell, by row key and column name.
    pub fn get(&self, key: &str, column: &str) -> Option<&Cell> {
        let c = self.column(column)?;
        let r = self.row(key)?;
        self.rows[r].1.get(c)
    }

    /// The table as CSV: a header (`key` and the columns) and a line a row.
    pub fn to_csv(&self) -> String {
        let mut out = String::from("key");
        for column in &self.columns {
            out.push(',');
            out.push_str(&quote(&column.name));
        }
        out.push('\n');
        for (key, cells) in &self.rows {
            out.push_str(&quote(key));
            for cell in cells {
                out.push(',');
                out.push_str(&cell.to_csv());
            }
            out.push('\n');
        }
        out
    }

    /// Reads CSV into a table with these columns (matched by the header's names, in any order).
    /// An error names the line and the column.
    pub fn from_csv(text: &str, columns: &[Column]) -> Result<Self, String> {
        let records = records(text)?;
        let Some((_, header)) = records.first() else {
            return Err("line 1: the header is missing".to_owned());
        };
        if header.first().map(String::as_str) != Some("key") {
            return Err("line 1: the first column is `key`".to_owned());
        }
        let mut order = Vec::new();
        for column in columns {
            let at = header
                .iter()
                .position(|h| *h == column.name)
                .ok_or_else(|| format!("line 1: no column `{}`", column.name))?;
            order.push(at);
        }
        let mut rows = Vec::new();
        for (line, fields) in records.iter().skip(1) {
            if fields.len() == 1 && fields[0].is_empty() {
                continue;
            }
            if fields.len() != header.len() {
                return Err(format!(
                    "line {line}: {} fields for {} columns",
                    fields.len(),
                    header.len()
                ));
            }
            let mut cells = Vec::with_capacity(columns.len());
            for (column, at) in columns.iter().zip(&order) {
                let cell = Cell::from_csv(&fields[*at], column.ty)
                    .map_err(|e| format!("line {line}, column `{}`: {e}", column.name))?;
                cells.push(cell);
            }
            rows.push((fields[0].clone(), cells));
        }
        let table = Self {
            row_type: None,
            columns: columns.to_vec(),
            rows,
        };
        table.validate()?;
        Ok(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weapons() -> DataTable {
        DataTable::parse(
            r#"(
                row_type: Some("game.Weapon"),
                columns: [
                    (name: "damage", type: Float),
                    (name: "rounds", type: Int),
                    (name: "automatic", type: Bool),
                    (name: "label", type: Text),
                    (name: "model", type: Asset),
                ],
                rows: [
                    ("rifle", [Float(12.5), Int(30), Bool(true), Text("Rifle, \"M4\""), Text("models/rifle.glb")]),
                    ("pistol", [Float(0.1), Int(12), Bool(false), Text(" Sidearm "), Text("models/pistol.glb")]),
                ],
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn a_csv_round_trip_is_lossless() {
        let table = weapons();
        let csv = table.to_csv();
        let back = DataTable::from_csv(&csv, &table.columns).unwrap();
        assert_eq!(back.rows, table.rows);
        assert_eq!(back.get("pistol", "damage"), Some(&Cell::Float(0.1)));
        assert_eq!(
            back.get("rifle", "label").and_then(Cell::as_text),
            Some("Rifle, \"M4\"")
        );
        // A multi-line cell survives too.
        let mut tall = table.clone();
        tall.rows[0].1[3] = Cell::Text("two\nlines".into());
        let again = DataTable::from_csv(&tall.to_csv(), &tall.columns).unwrap();
        assert_eq!(again.rows, tall.rows);
    }

    #[test]
    fn a_row_with_a_wrong_type_fails_with_its_line() {
        let table = weapons();
        let csv = "key,damage,rounds,automatic,label,model\nrifle,12.5,30,true,R,a.glb\nshotgun,heavy,8,false,S,b.glb\n";
        let error = DataTable::from_csv(csv, &table.columns).unwrap_err();
        assert!(error.starts_with("line 3, column `damage`"), "{error}");
        let error = DataTable::parse(
            r#"(columns: [(name: "rounds", type: Int)], rows: [("a", [Int(1)]), ("b", [Float(2.0)])])"#,
        )
        .unwrap_err();
        assert!(
            error.starts_with("line 3 (`b`), column `rounds`"),
            "{error}"
        );
    }

    /// Phase 54c: a table's columns are checked against the struct its `row_type` names.
    #[test]
    fn the_columns_are_checked_against_the_row_type() {
        let table = DataTable::parse(
            r#"(
                row_type: Some("game.Weapon"),
                columns: [(name: "damage", type: Float), (name: "rounds", type: Int), (name: "model", type: Asset)],
                rows: [("rifle", [Float(30.0), Int(30), Text("models/rifle.glb")])],
            )"#,
        )
        .unwrap();
        let field = |name: &str, ty: Option<ColumnType>| (name.to_owned(), ty);
        let weapon = [
            field("damage", Some(ColumnType::Float)),
            field("rounds", Some(ColumnType::Int)),
            field("model", Some(ColumnType::Text)),
        ];
        assert_eq!(table.check_row_type(&weapon), Ok(()));
        let wrong = [
            field("damage", Some(ColumnType::Int)),
            field("rounds", Some(ColumnType::Int)),
            field("model", Some(ColumnType::Text)),
            field("owner", None),
        ];
        let error = table.check_row_type(&wrong).unwrap_err();
        assert!(
            error.contains("the column `damage` is Float, and the field of `game.Weapon` is Int"),
            "{error}"
        );
        assert!(
            error.contains("the field `owner` of `game.Weapon` has no column"),
            "{error}"
        );
        let short = [field("damage", Some(ColumnType::Float))];
        let error = table.check_row_type(&short).unwrap_err();
        assert!(
            error.contains("the column `rounds` is not a field"),
            "{error}"
        );
    }
}
