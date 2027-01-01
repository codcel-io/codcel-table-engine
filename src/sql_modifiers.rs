// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! SQL modifiers for pushdown optimization.
//!
//! When the transpiler detects patterns like `=SORT(FILTER(table, condition))`, it can
//! push the outer operation (SORT → ORDER BY) into the SQL query itself rather than
//! performing it in-memory on the result. This module defines the modifier types that
//! are passed from generated code to the table engines.

/// SQL modifiers that can be pushed down into table operation queries.
///
/// These are detected at transpile time and passed to the table engine
/// so it can incorporate them directly into the SQL query.
///
/// # Examples
///
/// ```
/// use codcel_table_engine::sql_modifiers::{SqlModifiers, SqlAggregate};
///
/// // SORT(FILTER(...), 2, -1) → sorted by the second column, descending (see `arranged`)
/// let modifiers = SqlModifiers {
///     order_by: Some(vec![(2, true)]),
///     ..Default::default()
/// };
///
/// // UNIQUE(FILTER(...)) → each row once (see `arranged`)
/// let modifiers = SqlModifiers {
///     distinct: true,
///     ..Default::default()
/// };
///
/// // SUM(FILTER(...)) → SELECT SUM(col)
/// let modifiers = SqlModifiers {
///     aggregate: Some(SqlAggregate::Sum),
///     ..Default::default()
/// };
/// ```
use codcel_calculation_engine::arithmetic_base::{count, counta, max, min, sum};
use codcel_calculation_engine::array_base::{sort, unique};
use codcel_calculation_engine::excel_error::{err_to_box, ExcelError};
use codcel_calculation_engine::lookup_reference_base::if_empty_or_no_match;
use codcel_calculation_engine::statistical_base::average;
use codcel_calculation_engine::value::Value;
use codcel_calculation_engine::value_format::ValueFormat;
use std::error::Error;

#[derive(Debug, Clone, Default)]
pub struct SqlModifiers {
    /// ORDER BY clause: Vec of (column_index_1_based, descending).
    /// Maps from Excel SORT parameters to SQL ORDER BY.
    pub order_by: Option<Vec<(usize, bool)>>,
    /// When true, each row is returned once.
    /// Maps from Excel UNIQUE function.
    pub distinct: bool,
    /// Aggregate function to apply to selected columns.
    /// Changes the query from returning rows to returning a scalar.
    pub aggregate: Option<SqlAggregate>,
    /// LIMIT and OFFSET for positional access (e.g., LARGE/SMALL).
    /// Format: (limit, offset) — both 0-based for SQL.
    pub limit_offset: Option<(usize, usize)>,
}

impl SqlModifiers {
    /// Returns true if no modifiers are set (equivalent to default).
    pub fn is_empty(&self) -> bool {
        self.order_by.is_none()
            && !self.distinct
            && self.aggregate.is_none()
            && self.limit_offset.is_none()
    }

    /// Whether the query sorts the rows: only to find the largest or smallest numbers, for which it
    /// has a limit. [`arranged`](Self::arranged) does a SORT, as a database has its own order of text, and of rows
    /// that are equal.
    pub fn sorts_in_query(&self) -> bool {
        self.order_by.is_some() && self.limit_offset.is_some()
    }

    /// Whether the query has the limit. That of distinct rows comes after UNIQUE, which
    /// [`arranged`](Self::arranged) does.
    pub fn limits_in_query(&self) -> bool {
        self.limit_offset.is_some() && !self.distinct
    }

    /// The rows of a query with its SORT and UNIQUE done, as Excel does them: text in any case is equal,
    /// numbers come before text and logical values after it, blank cells are last, and equal rows stay in
    /// the order of the table.
    ///
    /// # Errors
    /// `#VALUE!` for a column to sort by that the rows do not have.
    pub fn arranged(
        &self,
        rows: Value,
        value_format: &ValueFormat,
    ) -> Result<Value, Box<dyn Error + Send + Sync>> {
        let rows = match &self.order_by {
            Some(order) if !self.sorts_in_query() => {
                let keys = order.iter().map(|&(column, _)| {
                    i32::try_from(column).map_or(Value::Error(ExcelError::Value), Value::I32)
                });
                let orders = order
                    .iter()
                    .map(|&(_, descending)| Value::I32(if descending { -1 } else { 1 }));
                sort(
                    rows,
                    Value::VecValue(keys.collect()),
                    Value::VecValue(orders.collect()),
                    Value::None,
                    value_format,
                )?
            }
            _ => rows,
        };
        if !self.distinct {
            return Ok(rows);
        }
        let unique = unique(rows, Value::None, Value::None, value_format)?;
        Ok(match (unique, self.limit_offset) {
            (Value::AreaValue(rows), Some((limit, offset))) => {
                Value::AreaValue(rows.into_iter().skip(offset).take(limit).collect())
            }
            (unique, _) => unique,
        })
    }
}

/// SQL aggregate functions that can replace in-memory Excel aggregation.
#[derive(Debug, Clone)]
pub enum SqlAggregate {
    /// SUM(col) — Excel SUM
    Sum,
    /// COUNT(*) — the number of rows, as COUNTIFS gives
    Count,
    /// COUNT(col) — Excel COUNT (counts numbers, not blank cells)
    CountNumbers,
    /// COUNT(col) — Excel COUNTA (counts non-null values)
    CountA,
    /// AVG(col) — Excel AVERAGE
    Average,
    /// SUM(col) / COUNT(*) — `SUMPRODUCT((A:A="x")*B:B)/SUMPRODUCT((A:A="x")*1)`, where a blank
    /// cell counts as 0, unlike in AVERAGE
    AverageOfRows,
    /// MIN(col) — Excel MIN
    Min,
    /// MAX(col) — Excel MAX
    Max,
    /// STDDEV_SAMP(col) — Excel STDEV / STDEV.S / DSTDEV (sample stdev, n-1 divisor)
    StdevS,
    /// STDDEV_POP(col) — Excel STDEVP / STDEV.P / DSTDEVP (population stdev, n divisor)
    StdevP,
    /// VAR_SAMP(col) — Excel VAR / VAR.S / DVAR (sample variance)
    VarS,
    /// VAR_POP(col) — Excel VARP / VAR.P / DVARP (population variance)
    VarP,
}

impl SqlAggregate {
    /// The aggregate of a FILTER that keeps no rows, from its `if_empty`
    /// (`filter_without_if_empty` when it has none). The calculation engine works it out, as it
    /// does when no table is queried: `SUM` of no rows is `#CALC!`, and `COUNT` of them is 0.
    ///
    /// # Errors
    /// The error Excel gives: that of FILTER, or `#VALUE!` for an `if_empty` that is no number.
    pub fn of_no_rows(
        &self,
        if_empty: Value,
        value_format: &ValueFormat,
    ) -> Result<Value, Box<dyn Error + Send + Sync>> {
        let kept = if_empty_or_no_match(if_empty);
        // COUNT and COUNTA take an error as a value.
        let counted = |kept: Result<Value, Box<dyn Error + Send + Sync>>| {
            vec![kept.unwrap_or_else(|error| Value::Error(ExcelError::from_err(error.as_ref())))]
        };
        match self {
            SqlAggregate::Count => Ok(Value::I32(0)),
            SqlAggregate::CountNumbers => count(counted(kept), value_format),
            SqlAggregate::CountA => counta(counted(kept), value_format),
            SqlAggregate::Sum => sum(vec![kept?], false, value_format),
            SqlAggregate::Average => average(vec![kept?], false, value_format),
            // The FILTER of these rows is not in the workbook: it divides by a count of 0.
            SqlAggregate::AverageOfRows => Err(err_to_box(ExcelError::Div0)),
            SqlAggregate::Min => min(vec![kept?], false, value_format),
            SqlAggregate::Max => max(vec![kept?], false, value_format),
            SqlAggregate::StdevS
            | SqlAggregate::StdevP
            | SqlAggregate::VarS
            | SqlAggregate::VarP => Err(err_to_box(ExcelError::Div0)),
        }
    }

    /// The aggregate of rows that hold no number, where Excel has one: `None` for the counts and
    /// for an average with blank cells as 0.
    pub fn of_no_numbers(&self) -> Option<Result<Value, Box<dyn Error + Send + Sync>>> {
        match self {
            SqlAggregate::Count
            | SqlAggregate::CountNumbers
            | SqlAggregate::CountA
            | SqlAggregate::AverageOfRows => None,
            SqlAggregate::Sum | SqlAggregate::Min | SqlAggregate::Max => Some(Ok(Value::F64(0.0))),
            _ => Some(Err(err_to_box(ExcelError::Div0))),
        }
    }

    /// Returns the SQL function name for this aggregate.
    pub fn sql_function(&self) -> &'static str {
        match self {
            SqlAggregate::Sum => "SUM",
            SqlAggregate::Count => "COUNT",
            SqlAggregate::CountNumbers => "COUNT",
            SqlAggregate::CountA => "COUNT",
            SqlAggregate::Average | SqlAggregate::AverageOfRows => "AVG",
            SqlAggregate::Min => "MIN",
            SqlAggregate::Max => "MAX",
            SqlAggregate::StdevS => "STDDEV_SAMP",
            SqlAggregate::StdevP => "STDDEV_POP",
            SqlAggregate::VarS => "VAR_SAMP",
            SqlAggregate::VarP => "VAR_POP",
        }
    }

    /// Builds a SQL SELECT expression for an aggregate over one or more numeric columns.
    ///
    /// Matches Excel behavior where aggregate functions (AVERAGE, SUM, MIN, MAX) ignore
    /// non-numeric values. When applied to a multi-column range, they operate on ALL
    /// numeric cells as one flat set.
    ///
    /// The `numeric_cols` should already be formatted/quoted by the caller (e.g. `"c3"` for
    /// DataFusion or `"\"c3\""` for PostgreSQL).
    ///
    /// Returns a SQL expression suitable for use in `SELECT {expr} FROM ...`.
    pub fn build_aggregate_select(&self, numeric_cols: &[String]) -> String {
        match self {
            SqlAggregate::Count | SqlAggregate::CountA => {
                // COUNT already uses "*" - handled by caller
                "COUNT(*)".to_string()
            }
            SqlAggregate::CountNumbers => {
                let counts: Vec<String> = numeric_cols
                    .iter()
                    .map(|c| format!("COUNT({})", c))
                    .collect();
                counts.join(" + ")
            }
            SqlAggregate::AverageOfRows => {
                let sums: Vec<String> = numeric_cols
                    .iter()
                    .map(|c| format!("COALESCE(SUM({}), 0)", c))
                    .collect();
                format!(
                    "CAST({} AS DOUBLE PRECISION) / NULLIF(COUNT(*), 0)",
                    sums.join(" + ")
                )
            }
            SqlAggregate::Average => {
                if numeric_cols.len() == 1 {
                    format!("AVG({})", numeric_cols[0])
                } else {
                    // Excel AVERAGE: flat average across all numeric cells
                    // (SUM(c2) + SUM(c3) + ...) / NULLIF(COUNT(c2) + COUNT(c3) + ..., 0)
                    let sums: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("COALESCE(SUM({}), 0)", c))
                        .collect();
                    let counts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("COUNT({})", c))
                        .collect();
                    // Sums and counts of whole numbers would be divided as whole numbers.
                    format!(
                        "CAST({} AS DOUBLE PRECISION) / NULLIF({}, 0)",
                        sums.join(" + "),
                        counts.join(" + ")
                    )
                }
            }
            SqlAggregate::Sum => {
                if numeric_cols.len() == 1 {
                    format!("SUM({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("COALESCE(SUM({}), 0)", c))
                        .collect();
                    parts.join(" + ")
                }
            }
            SqlAggregate::Min => {
                if numeric_cols.len() == 1 {
                    format!("MIN({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> =
                        numeric_cols.iter().map(|c| format!("MIN({})", c)).collect();
                    format!("LEAST({})", parts.join(", "))
                }
            }
            SqlAggregate::Max => {
                if numeric_cols.len() == 1 {
                    format!("MAX({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> =
                        numeric_cols.iter().map(|c| format!("MAX({})", c)).collect();
                    format!("GREATEST({})", parts.join(", "))
                }
            }
            // D-function pushdown uses a single column from the database range,
            // so the single-column branch is the expected path for these variants.
            // A multi-column fallback materializes the column expressions.
            SqlAggregate::StdevS => {
                if numeric_cols.len() == 1 {
                    format!("STDDEV_SAMP({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("STDDEV_SAMP({})", c))
                        .collect();
                    parts.join(", ")
                }
            }
            SqlAggregate::StdevP => {
                if numeric_cols.len() == 1 {
                    format!("STDDEV_POP({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("STDDEV_POP({})", c))
                        .collect();
                    parts.join(", ")
                }
            }
            SqlAggregate::VarS => {
                if numeric_cols.len() == 1 {
                    format!("VAR_SAMP({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("VAR_SAMP({})", c))
                        .collect();
                    parts.join(", ")
                }
            }
            SqlAggregate::VarP => {
                if numeric_cols.len() == 1 {
                    format!("VAR_POP({})", numeric_cols[0])
                } else {
                    let parts: Vec<String> = numeric_cols
                        .iter()
                        .map(|c| format!("VAR_POP({})", c))
                        .collect();
                    parts.join(", ")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codcel_calculation_engine::lookup_reference_base::filter_without_if_empty;

    /// SORT and UNIQUE of rows, in the order and with the equal rows that Excel has.
    #[test]
    fn rows_are_arranged_as_in_excel() {
        let format = ValueFormat::from_language("en-US");
        let text = |text: &str| Value::String(text.to_string());
        let rows = || {
            Value::AreaValue(vec![
                vec![text("bob"), Value::I32(1)],
                vec![text("Ann"), Value::I32(2)],
                vec![Value::None, Value::I32(1)],
                vec![Value::I32(7), Value::I32(2)],
                vec![text("ANN"), Value::I32(2)],
            ])
        };
        let first = |modifiers: &SqlModifiers| match modifiers.arranged(rows(), &format).unwrap() {
            Value::AreaValue(rows) => rows.iter().map(|row| row[0].clone()).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let by = |order: Vec<(usize, bool)>| SqlModifiers {
            order_by: Some(order),
            ..Default::default()
        };
        assert_eq!(
            first(&by(vec![(1, false)])),
            [
                Value::I32(7),
                text("Ann"),
                text("ANN"),
                text("bob"),
                Value::None
            ]
        );
        assert_eq!(
            first(&by(vec![(1, true)])),
            [
                text("bob"),
                text("Ann"),
                text("ANN"),
                Value::I32(7),
                Value::None
            ]
        );
        assert_eq!(
            first(&by(vec![(2, true)])),
            [
                text("Ann"),
                Value::I32(7),
                text("ANN"),
                text("bob"),
                Value::None
            ]
        );
        let distinct = SqlModifiers {
            distinct: true,
            ..by(vec![(2, true), (1, false)])
        };
        assert_eq!(
            first(&distinct),
            [Value::I32(7), text("Ann"), text("bob"), Value::None]
        );
        assert!(by(vec![(3, true)]).arranged(rows(), &format).is_err());
    }

    /// Excel's results of each aggregate around a FILTER that keeps nothing.
    #[test]
    fn aggregates_of_no_rows() {
        use SqlAggregate::*;
        let format = ValueFormat::from_language("en-US");
        let of = |aggregate: &SqlAggregate, if_empty: Value| {
            aggregate
                .of_no_rows(if_empty, &format)
                .map_err(|error| ExcelError::from_err(error.as_ref()))
                .and_then(|value| value.f64(&format).map_err(|_| ExcelError::Value))
        };
        for aggregate in [Sum, Average, Min, Max] {
            let none = of(&aggregate, filter_without_if_empty());
            assert_eq!(none, Err(ExcelError::Calc), "{aggregate:?}");
            assert_eq!(of(&aggregate, Value::I32(5)), Ok(5.0), "{aggregate:?}");
            assert_eq!(of(&aggregate, Value::None), Ok(0.0), "{aggregate:?}");
            let text = of(&aggregate, Value::String("none".to_string()));
            assert_eq!(text, Err(ExcelError::Value), "{aggregate:?}");
        }
        assert_eq!(of(&AverageOfRows, Value::None), Err(ExcelError::Div0));
        assert_eq!(of(&CountNumbers, filter_without_if_empty()), Ok(0.0));
        assert_eq!(of(&CountNumbers, Value::I32(5)), Ok(1.0));
        assert_eq!(of(&CountA, filter_without_if_empty()), Ok(1.0));
        assert_eq!(of(&CountA, Value::String(String::new())), Ok(1.0));
    }
}
