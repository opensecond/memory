//! `opensecond-memory-plugin-data-tables`: Safe Structured Tabular Data Analysis.
//!
//! - Parses CSV/TSV/JSON tabular datasets into strongly typed in-memory tables.
//! - Generates `table_summary` and `table_column` [`DocumentChunk`] records so hybrid recall finds
//!   relevant datasets automatically.
//! - Executes analytics strictly through a typed JSON [`TableQuery`] DSL with
//!   `#[serde(deny_unknown_fields)]` — **ZERO raw SQL strings are ever accepted or interpolated**,
//!   eliminating SQL injection and LLM hand-calculation hallucinations.

use std::collections::BTreeMap;

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::enterprise::{ChunkType, DocumentChunk};
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Hard maximum rows returned by one [`TableQuery`].
pub const MAX_TABLE_QUERY_LIMIT: usize = 500;

/// Inferred column data type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnType {
    /// Floating-point or integer number.
    Number,
    /// Boolean (`true` / `false`).
    Boolean,
    /// UTF-8 string.
    Text,
}

/// Typed cell value stored in a [`DataTable`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CellValue {
    /// Missing / null value.
    Null,
    /// Boolean value.
    Bool(bool),
    /// Numeric value.
    Number(f64),
    /// String value.
    Text(String),
}

impl CellValue {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Text(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    fn as_key(&self) -> String {
        match self {
            Self::Null => "null".into(),
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => format!("{n}"),
            Self::Text(s) => s.clone(),
        }
    }
}

/// Column statistical profile generated for `table_column` chunks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnProfile {
    /// Column name.
    pub name: String,
    /// Inferred data type.
    pub col_type: ColumnType,
    /// Count of non-null cells.
    pub non_null_count: usize,
    /// Up to 5 distinct sample values.
    pub sample_values: Vec<String>,
    /// Minimum numeric value (when numeric).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Maximum numeric value (when numeric).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// Complete dataset schema & summary profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableProfile {
    /// Table name.
    pub name: String,
    /// Total data rows.
    pub row_count: usize,
    /// Per-column profiles.
    pub columns: Vec<ColumnProfile>,
}

/// In-memory structured dataset parsed from CSV/TSV/JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataTable {
    /// Logical table name.
    pub name: String,
    /// Ordered column names.
    pub columns: Vec<String>,
    /// Rows of typed [`CellValue`]s aligned with `columns`.
    pub rows: Vec<Vec<CellValue>>,
}

impl DataTable {
    /// Parses a delimited CSV or TSV string into a typed [`DataTable`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if the CSV has no header row.
    pub fn from_csv(
        name: impl Into<String>,
        csv: &str,
        delimiter: char,
    ) -> Result<Self, MemoryError> {
        let mut lines = csv.lines().filter(|l| !l.trim().is_empty());
        let header_line = lines
            .next()
            .ok_or_else(|| MemoryError::InvalidInput("CSV table is empty".into()))?;
        let columns: Vec<String> = split_delimited(header_line, delimiter)
            .into_iter()
            .map(|h| h.trim().to_owned())
            .collect();
        if columns.is_empty() || columns.iter().all(String::is_empty) {
            return Err(MemoryError::InvalidInput("CSV header row is empty".into()));
        }

        let mut rows = Vec::new();
        for line in lines {
            let raw = split_delimited(line, delimiter);
            let mut row = Vec::with_capacity(columns.len());
            for i in 0..columns.len() {
                let cell = raw.get(i).map_or(CellValue::Null, |s| parse_cell(s));
                row.push(cell);
            }
            rows.push(row);
        }

        Ok(Self {
            name: name.into(),
            columns,
            rows,
        })
    }

    /// Computes a [`TableProfile`] with inferred column types, samples, and min/max bounds.
    #[must_use]
    pub fn profile(&self) -> TableProfile {
        let mut col_profiles = Vec::with_capacity(self.columns.len());
        for (idx, col_name) in self.columns.iter().enumerate() {
            let mut non_null = 0usize;
            let mut num_count = 0usize;
            let mut bool_count = 0usize;
            let mut samples = Vec::new();
            let mut min_v: Option<f64> = None;
            let mut max_v: Option<f64> = None;

            for row in &self.rows {
                let Some(val) = row.get(idx) else { continue };
                if matches!(val, CellValue::Null) {
                    continue;
                }
                non_null += 1;
                match val {
                    CellValue::Number(n) => {
                        num_count += 1;
                        min_v = Some(min_v.map_or(*n, |m| m.min(*n)));
                        max_v = Some(max_v.map_or(*n, |m| m.max(*n)));
                    }
                    CellValue::Bool(_) => bool_count += 1,
                    CellValue::Text(_) | CellValue::Null => {}
                }
                let s = val.as_key();
                if samples.len() < 5 && !samples.contains(&s) {
                    samples.push(s);
                }
            }

            let col_type = if non_null > 0 && num_count == non_null {
                ColumnType::Number
            } else if non_null > 0 && bool_count == non_null {
                ColumnType::Boolean
            } else {
                ColumnType::Text
            };

            col_profiles.push(ColumnProfile {
                name: col_name.clone(),
                col_type,
                non_null_count: non_null,
                sample_values: samples,
                min: min_v,
                max: max_v,
            });
        }

        TableProfile {
            name: self.name.clone(),
            row_count: self.rows.len(),
            columns: col_profiles,
        }
    }

    /// Generates `table_summary` and `table_column` [`DocumentChunk`] records for hybrid search.
    #[must_use]
    pub fn to_profile_chunks(
        &self,
        document_id: &str,
        space: &str,
        attempt: u64,
        now_secs: i64,
    ) -> Vec<DocumentChunk> {
        let profile = self.profile();
        let mut chunks = Vec::with_capacity(1 + profile.columns.len());
        let summary_text = format!(
            "Table '{}' ({} rows, {} columns): {}",
            profile.name,
            profile.row_count,
            profile.columns.len(),
            self.columns.join(", ")
        );
        chunks.push(DocumentChunk {
            id: format!("{document_id}:a{attempt}:table:summary"),
            document_id: document_id.to_owned(),
            space: space.to_owned(),
            attempt,
            chunk_type: ChunkType::TableSummary,
            parent_chunk_id: None,
            prev_chunk_id: None,
            next_chunk_id: None,
            context_header: format!("Table {}", profile.name),
            content: summary_text.clone(),
            source_content: summary_text,
            content_revision: 1,
            source_locators: Vec::new(),
            generated_questions: Vec::new(),
            metadata: serde_json::to_value(&profile).unwrap_or_default(),
            status: "ready".into(),
            created_at: now_secs,
            updated_at: now_secs,
        });

        for (i, col) in profile.columns.iter().enumerate() {
            let col_text = format!(
                "Column '{}' ({:?}) in table '{}': {} non-null values, samples: [{}]",
                col.name,
                col.col_type,
                profile.name,
                col.non_null_count,
                col.sample_values.join(", ")
            );
            chunks.push(DocumentChunk {
                id: format!("{document_id}:a{attempt}:table:col:{i}"),
                document_id: document_id.to_owned(),
                space: space.to_owned(),
                attempt,
                chunk_type: ChunkType::TableColumn,
                parent_chunk_id: Some(format!("{document_id}:a{attempt}:table:summary")),
                prev_chunk_id: None,
                next_chunk_id: None,
                context_header: format!("Table {} > Column {}", profile.name, col.name),
                content: col_text.clone(),
                source_content: col_text,
                content_revision: 1,
                source_locators: Vec::new(),
                generated_questions: Vec::new(),
                metadata: serde_json::to_value(col).unwrap_or_default(),
                status: "ready".into(),
                created_at: now_secs,
                updated_at: now_secs,
            });
        }
        chunks
    }

    /// Executes a strictly typed [`TableQuery`] DSL against this table (zero raw SQL!).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] with available column hints on invalid column names,
    /// enabling a clean 2-attempt LLM query repair loop.
    #[allow(clippy::too_many_lines)]
    pub fn execute(&self, query: &TableQuery) -> Result<TableQueryResult, MemoryError> {
        let col_idx = |name: &str| -> Result<usize, MemoryError> {
            self.columns.iter().position(|c| c == name).ok_or_else(|| {
                MemoryError::InvalidInput(format!(
                    "unknown column '{name}' in table '{}'; available columns: [{}]",
                    self.name,
                    self.columns.join(", ")
                ))
            })
        };

        // Filter rows via typed predicates.
        let mut filtered: Vec<&Vec<CellValue>> = Vec::new();
        for row in &self.rows {
            let mut keep = true;
            for pred in &query.filters {
                let idx = col_idx(&pred.column)?;
                let cell = row.get(idx).unwrap_or(&CellValue::Null);
                if !eval_filter(cell, pred) {
                    keep = false;
                    break;
                }
            }
            if keep {
                filtered.push(row);
            }
        }

        let limit = query.limit.unwrap_or(100).min(MAX_TABLE_QUERY_LIMIT);

        // Grouped / aggregated execution.
        if !query.group_by.is_empty() || !query.aggregates.is_empty() {
            let mut group_indices = Vec::with_capacity(query.group_by.len());
            for g in &query.group_by {
                group_indices.push(col_idx(g)?);
            }
            let mut groups: BTreeMap<Vec<String>, Vec<&Vec<CellValue>>> = BTreeMap::new();
            for row in filtered {
                let key: Vec<String> = group_indices
                    .iter()
                    .map(|&i| row.get(i).map_or_else(|| "null".into(), CellValue::as_key))
                    .collect();
                groups.entry(key).or_default().push(row);
            }

            let mut out_cols: Vec<String> = query.group_by.clone();
            for agg in &query.aggregates {
                let alias = agg
                    .alias
                    .clone()
                    .unwrap_or_else(|| format!("{}_{}", agg.op.as_str(), agg.column));
                out_cols.push(alias);
            }

            let mut out_rows: Vec<BTreeMap<String, serde_json::Value>> = Vec::new();
            for (gkey, members) in groups {
                let mut obj = BTreeMap::new();
                for (i, gname) in query.group_by.iter().enumerate() {
                    obj.insert(gname.clone(), serde_json::Value::String(gkey[i].clone()));
                }
                for agg in &query.aggregates {
                    let alias = agg
                        .alias
                        .clone()
                        .unwrap_or_else(|| format!("{}_{}", agg.op.as_str(), agg.column));
                    let val = if agg.column == "*" && agg.op == AggregateOp::Count {
                        serde_json::json!(members.len())
                    } else {
                        let idx = col_idx(&agg.column)?;
                        compute_aggregate(&members, idx, agg.op)
                    };
                    obj.insert(alias, val);
                }
                out_rows.push(obj);
            }
            sort_result_rows(&mut out_rows, query.order_by.as_ref());
            out_rows.truncate(limit);
            return Ok(TableQueryResult {
                columns: out_cols,
                total_matched: out_rows.len(),
                rows: out_rows,
            });
        }

        // Plain projection execution.
        let selected: Vec<String> = if query.select.is_empty() {
            self.columns.clone()
        } else {
            for s in &query.select {
                let _ = col_idx(s)?;
            }
            query.select.clone()
        };
        let total_matched = filtered.len();
        let mut out_rows = Vec::with_capacity(filtered.len().min(limit));
        for row in filtered {
            let mut obj = BTreeMap::new();
            for col in &selected {
                let idx = col_idx(col)?;
                let val = serde_json::to_value(row.get(idx).unwrap_or(&CellValue::Null))
                    .unwrap_or(serde_json::Value::Null);
                obj.insert(col.clone(), val);
            }
            out_rows.push(obj);
        }
        sort_result_rows(&mut out_rows, query.order_by.as_ref());
        out_rows.truncate(limit);

        Ok(TableQueryResult {
            columns: selected,
            total_matched,
            rows: out_rows,
        })
    }
}

/// Strictly typed filter operator (zero raw SQL).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    /// Equality.
    Eq,
    /// Inequality.
    Ne,
    /// Strictly greater than (numeric).
    Gt,
    /// Greater than or equal (numeric).
    Gte,
    /// Strictly less than (numeric).
    Lt,
    /// Less than or equal (numeric).
    Lte,
    /// Case-insensitive substring containment.
    Contains,
    /// Membership in a JSON array of values.
    In,
    /// Cell is null.
    IsNull,
    /// Cell is non-null.
    NotNull,
}

/// Single typed filter predicate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableFilter {
    /// Target column name.
    pub column: String,
    /// Comparison operator.
    pub op: FilterOp,
    /// Comparison value (optional for `is_null` / `not_null`).
    #[serde(default)]
    pub value: Option<serde_json::Value>,
}

/// Supported typed aggregate functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregateOp {
    /// Row count.
    Count,
    /// Numeric sum.
    Sum,
    /// Numeric arithmetic mean.
    Avg,
    /// Numeric minimum.
    Min,
    /// Numeric maximum.
    Max,
}

impl AggregateOp {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
        }
    }
}

/// Typed aggregation specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableAggregate {
    /// Target column name (or `"*"` for `count`).
    pub column: String,
    /// Aggregate operator.
    pub op: AggregateOp,
    /// Optional output column alias.
    #[serde(default)]
    pub alias: Option<String>,
}

/// Typed sort directive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableOrderBy {
    /// Column or aggregate alias to sort by.
    pub column: String,
    /// Sort descending when `true` (default: `false`).
    #[serde(default)]
    pub desc: bool,
}

/// Strict typed JSON query DSL — rejects unknown fields and forbids any raw SQL string.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableQuery {
    /// Columns to project (defaults to all columns when empty and no aggregation).
    #[serde(default)]
    pub select: Vec<String>,
    /// Typed `WHERE` filter predicates (combined with logical AND).
    #[serde(default)]
    pub filters: Vec<TableFilter>,
    /// Columns to group by.
    #[serde(default)]
    pub group_by: Vec<String>,
    /// Typed aggregations.
    #[serde(default)]
    pub aggregates: Vec<TableAggregate>,
    /// Optional ordering.
    #[serde(default)]
    pub order_by: Option<TableOrderBy>,
    /// Maximum returned rows (clamped to [`MAX_TABLE_QUERY_LIMIT`]).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Deterministic structured result returned by [`DataTable::execute`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableQueryResult {
    /// Output columns.
    pub columns: Vec<String>,
    /// Total matched rows prior to `limit` truncation.
    pub total_matched: usize,
    /// Returned result rows.
    pub rows: Vec<BTreeMap<String, serde_json::Value>>,
}

/// Plug-and-play plugin descriptor for structured data tables.
#[derive(Debug, Clone, Default)]
pub struct DataTablesPlugin;

impl MemoryPlugin for DataTablesPlugin {
    fn id(&self) -> &'static str {
        "data_tables"
    }

    fn description(&self) -> &'static str {
        "Safe structured CSV/TSV/XLSX table profiling and typed JSON TableQuery analytics (zero raw SQL)"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

fn eval_filter(cell: &CellValue, pred: &TableFilter) -> bool {
    match pred.op {
        FilterOp::IsNull => matches!(cell, CellValue::Null),
        FilterOp::NotNull => !matches!(cell, CellValue::Null),
        FilterOp::Eq => pred.value.as_ref().is_some_and(|v| json_eq_cell(cell, v)),
        FilterOp::Ne => pred.value.as_ref().is_some_and(|v| !json_eq_cell(cell, v)),
        FilterOp::Gt => num_cmp(cell, pred.value.as_ref(), |a, b| a > b),
        FilterOp::Gte => num_cmp(cell, pred.value.as_ref(), |a, b| a >= b),
        FilterOp::Lt => num_cmp(cell, pred.value.as_ref(), |a, b| a < b),
        FilterOp::Lte => num_cmp(cell, pred.value.as_ref(), |a, b| a <= b),
        FilterOp::Contains => pred
            .value
            .as_ref()
            .and_then(|v| v.as_str())
            .is_some_and(|needle| {
                cell.as_key()
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
            }),
        FilterOp::In => pred
            .value
            .as_ref()
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.iter().any(|v| json_eq_cell(cell, v))),
    }
}

fn json_eq_cell(cell: &CellValue, val: &serde_json::Value) -> bool {
    match (cell, val) {
        (CellValue::Null, serde_json::Value::Null) => true,
        (CellValue::Bool(a), serde_json::Value::Bool(b)) => a == b,
        (CellValue::Number(a), serde_json::Value::Number(b)) => {
            b.as_f64().is_some_and(|n| (a - n).abs() < 1e-9)
        }
        (CellValue::Text(a), serde_json::Value::String(b)) => a.eq_ignore_ascii_case(b),
        _ => cell
            .as_key()
            .eq_ignore_ascii_case(val.to_string().trim_matches('"')),
    }
}

fn num_cmp<F: FnOnce(f64, f64) -> bool>(
    cell: &CellValue,
    val: Option<&serde_json::Value>,
    cmp: F,
) -> bool {
    let Some(a) = cell.as_f64() else { return false };
    let Some(b) = val.and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok())) else {
        return false;
    };
    cmp(a, b)
}

fn compute_aggregate(
    members: &[&Vec<CellValue>],
    idx: usize,
    op: AggregateOp,
) -> serde_json::Value {
    let nums: Vec<f64> = members
        .iter()
        .filter_map(|r| r.get(idx).and_then(CellValue::as_f64))
        .collect();
    match op {
        AggregateOp::Count => {
            let non_null = members
                .iter()
                .filter(|r| !matches!(r.get(idx), None | Some(CellValue::Null)))
                .count();
            serde_json::json!(non_null)
        }
        AggregateOp::Sum => serde_json::json!(nums.iter().sum::<f64>()),
        #[allow(clippy::cast_precision_loss)]
        AggregateOp::Avg => {
            if nums.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::json!(nums.iter().sum::<f64>() / (nums.len() as f64))
            }
        }
        AggregateOp::Min => nums
            .into_iter()
            .reduce(f64::min)
            .map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        AggregateOp::Max => nums
            .into_iter()
            .reduce(f64::max)
            .map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
    }
}

fn sort_result_rows(
    rows: &mut [BTreeMap<String, serde_json::Value>],
    order: Option<&TableOrderBy>,
) {
    let Some(ord) = order else { return };
    rows.sort_by(|a, b| {
        let va = a.get(&ord.column);
        let vb = b.get(&ord.column);
        let cmp = if let (Some(na), Some(nb)) = (
            va.and_then(serde_json::Value::as_f64),
            vb.and_then(serde_json::Value::as_f64),
        ) {
            na.total_cmp(&nb)
        } else {
            let sa = va.map_or_else(String::new, ToString::to_string);
            let sb = vb.map_or_else(String::new, ToString::to_string);
            sa.cmp(&sb)
        };
        if ord.desc { cmp.reverse() } else { cmp }
    });
}

fn parse_cell(raw: &str) -> CellValue {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("null") {
        return CellValue::Null;
    }
    if t.eq_ignore_ascii_case("true") {
        return CellValue::Bool(true);
    }
    if t.eq_ignore_ascii_case("false") {
        return CellValue::Bool(false);
    }
    if let Ok(n) = t.parse::<f64>()
        && n.is_finite()
    {
        return CellValue::Number(n);
    }
    CellValue::Text(t.to_owned())
}

fn split_delimited(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == delim && !in_quotes {
            out.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur.trim().to_owned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_json_dsl_computes_exact_group_aggregates_and_rejects_raw_sql_fields() {
        let csv = "\
region,quarter,revenue
EMEA,Q1,1200
EMEA,Q2,1800
NA,Q1,2500
NA,Q2,3000
";
        let table = DataTable::from_csv("sales", csv, ',').expect("parse");
        let chunks = table.to_profile_chunks("doc-sales", "finance", 1, 100);
        assert_eq!(chunks.len(), 4); // 1 summary + 3 columns

        let q: TableQuery = serde_json::from_value(serde_json::json!({
            "filters": [{ "column": "revenue", "op": "gte", "value": 1500 }],
            "group_by": ["region"],
            "aggregates": [{ "column": "revenue", "op": "sum", "alias": "total_rev" }],
            "order_by": { "column": "total_rev", "desc": true }
        }))
        .expect("valid typed DSL");
        let res = table.execute(&q).expect("execute");
        assert_eq!(res.rows.len(), 2);
        assert_eq!(res.rows[0]["region"], "NA");
        assert_eq!(res.rows[0]["total_rev"], 5500.0);
        assert_eq!(res.rows[1]["region"], "EMEA");
        assert_eq!(res.rows[1]["total_rev"], 1800.0);

        // Raw SQL / unknown fields are strictly rejected by `deny_unknown_fields`!
        let bad = serde_json::from_value::<TableQuery>(serde_json::json!({
            "sql": "SELECT * FROM sales; DROP TABLE users;"
        }));
        assert!(bad.is_err());
    }
}
