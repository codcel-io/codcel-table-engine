// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! The query for SUMIF and COUNTIF of a table: the rows counted and added up for each value of a
//! column, so that the functions themselves still decide which values meet the condition.
//!
//! A column can have as many values as rows. Rows that are known to meet the condition, or known not
//! to, are then put together under one value that does the same.

use crate::column_type::ColumnType;
use codcel_calculation_engine::excel_error::ExcelError;
use codcel_calculation_engine::value::Value;
use codcel_calculation_engine::value_format::ValueFormat;

/// What a condition says about the rows before their values are read.
#[derive(Debug, PartialEq)]
enum Known {
    /// The condition compares numbers.
    Number(&'static str, f64),
    /// Only a text with these characters in it, in any case, can be equal to the condition's value.
    /// The text has no others when the last field is true.
    Text(String, bool),
}

/// The query with a row for each value of `column`: the value, the number of rows and the total of
/// their cells in `total`, or NULL without one. The columns and the table are quoted already, and
/// `column_type` is that of `column`.
///
/// `condition` is the condition of a SUMIF or COUNTIF. The rows of the result give the same count and
/// total for it as the table's do. A row without a value is for blank cells, or for others that do the
/// same for the condition.
pub fn totals_by_value_query(
    column: &str,
    column_type: &ColumnType,
    total: Option<&str>,
    table: &str,
    condition: &Value,
    value_format: &ValueFormat,
) -> String {
    let double = |cell: &str| format!("CAST({cell} AS DOUBLE PRECISION)");
    let cell = if column_type.is_numeric() {
        double(column)
    } else {
        column.to_string()
    };
    let total = double(total.unwrap_or("NULL"));
    let rows = "CAST(COUNT(*) AS DOUBLE PRECISION), SUM(codcel_total)";
    match known(condition, value_format) {
        Some(Known::Number(operator, number)) if column_type.is_numeric() => {
            // The least cell of those that meet the condition does too, and so for the others.
            // #N/A is stored as NaN, which a database takes for the greatest number.
            let not_an_error = if operator.starts_with('>') {
                format!(" AND {cell} <= {:e}", f64::MAX)
            } else {
                String::new()
            };
            let number = format!("CAST('{number:e}' AS DOUBLE PRECISION)");
            format!(
                "SELECT MIN(codcel_value) AS {column}, {rows} FROM (SELECT {cell} AS codcel_value, \
                 {cell} {operator} {number}{not_an_error} AS codcel_met, {total} AS codcel_total \
                 FROM {table}) AS codcel_rows GROUP BY codcel_met"
            )
        }
        known => {
            let value = match known {
                Some(Known::Text(text, is_whole)) if column_type.is_text() => {
                    let text = text.replace('\'', "''");
                    let found = if is_whole {
                        format!("UPPER({column}) = '{text}'")
                    } else {
                        format!("STRPOS(UPPER({column}), '{text}') > 0")
                    };
                    // A cell that starts with * may be a formula's, whose text is not known here.
                    format!("CASE WHEN {found} OR {column} LIKE '*%' THEN {column} END")
                }
                _ => cell,
            };
            format!(
                "SELECT codcel_value AS {column}, {rows} FROM (SELECT {value} AS codcel_value, \
                 {total} AS codcel_total FROM {table}) AS codcel_rows GROUP BY codcel_value"
            )
        }
    }
}

/// What `condition` says of the rows. `None` when each value has to be looked at.
fn known(condition: &Value, value_format: &ValueFormat) -> Option<Known> {
    if condition.is_none() {
        // A blank cell as a condition is 0.
        return Some(Known::Number("=", 0.0));
    }
    if matches!(
        condition,
        Value::Error(_)
            | Value::VecValue(_)
            | Value::OptionVecValue(_)
            | Value::AreaValue(_)
            | Value::OptionAreaValue(_)
    ) {
        return None;
    }
    let condition = condition.string(value_format).ok()?;
    let condition = condition.trim();
    let (operator, value) = ["<>", "<=", ">=", "<", ">", "="]
        .into_iter()
        .find_map(|operator| Some((operator, condition.strip_prefix(operator)?)))
        .unwrap_or(("=", condition));
    let value = value.trim();
    if value.is_empty() || matches!(value.to_lowercase().as_str(), "true" | "false") {
        return None;
    }
    if ExcelError::from_legacy_string(&value.to_uppercase()).is_some() {
        return None;
    }
    if let Ok(number) = Value::String(value.to_lowercase()).f64(value_format) {
        return number
            .is_finite()
            .then_some(Known::Number(operator, number));
    }
    // The database may not know the capitals of letters that are not ASCII.
    if !matches!(operator, "=" | "<>") || !value.is_ascii() {
        return None;
    }
    let is_whole = !value.contains(['*', '?', '~']);
    let part = value
        .split(['*', '?', '~'])
        .max_by_key(|part| part.len())
        .filter(|part| !part.is_empty())?;
    Some(Known::Text(
        part.to_uppercase(),
        is_whole && !condition.contains("= "),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(condition: &str) -> Option<Known> {
        known(
            &Value::String(condition.to_string()),
            &ValueFormat::default(),
        )
    }

    #[test]
    fn a_condition_says_which_rows_can_meet_it() {
        assert_eq!(of("7"), Some(Known::Number("=", 7.0)));
        assert_eq!(of(" >= 2.5"), Some(Known::Number(">=", 2.5)));
        assert_eq!(of("<>0"), Some(Known::Number("<>", 0.0)));
        assert_eq!(of("Bath"), Some(Known::Text("BATH".to_string(), true)));
        assert_eq!(of("<>it's"), Some(Known::Text("IT'S".to_string(), true)));
        assert_eq!(of("b*ath?"), Some(Known::Text("ATH".to_string(), false)));
        assert_eq!(of("a~*long"), Some(Known::Text("LONG".to_string(), false)));
        // "= abc" is the text with the space.
        assert_eq!(of("= abc"), Some(Known::Text("ABC".to_string(), false)));
        for condition in [
            "", "=", "<>", "*", "TRUE", "<>false", "#N/A", ">m", "<=Bath", "Zürich",
        ] {
            assert_eq!(of(condition), None, "{condition}");
        }
        let format = ValueFormat::default();
        assert_eq!(known(&Value::None, &format), Some(Known::Number("=", 0.0)));
        assert_eq!(known(&Value::Bool(true), &format), None);
        let several = Value::VecValue(vec![Value::I32(1), Value::I32(2)]);
        assert_eq!(known(&several, &format), None);
    }

    #[test]
    fn the_query_has_a_row_for_each_value_that_matters() {
        let query = |column_type, condition: &str, total| {
            let condition = Value::String(condition.to_string());
            let format = ValueFormat::default();
            totals_by_value_query("c1", &column_type, total, "t", &condition, &format)
        };
        let sql = query(ColumnType::Text, "it's", Some("c2"));
        assert!(sql.contains("CASE WHEN UPPER(c1) = 'IT''S' OR c1 LIKE '*%' THEN c1 END"));
        assert!(sql.contains("CAST(c2 AS DOUBLE PRECISION) AS codcel_total"));
        assert!(sql.ends_with("GROUP BY codcel_value"));
        let sql = query(ColumnType::OnlyText, "b*", None);
        assert!(sql.contains("STRPOS(UPPER(c1), 'B') > 0"));
        assert!(sql.contains("CAST(NULL AS DOUBLE PRECISION)"));
        let sql = query(ColumnType::Double, ">5", None);
        assert!(sql.contains("> CAST('5e0' AS DOUBLE PRECISION) AND"));
        assert!(sql.ends_with("GROUP BY codcel_met"));
        // A number is not looked for in text by its characters: "7.0" is 7.
        assert!(query(ColumnType::Text, "7", None).contains("SELECT c1 AS codcel_value"));
        assert!(query(ColumnType::Double, "x", None).ends_with("GROUP BY codcel_value"));
    }
}
