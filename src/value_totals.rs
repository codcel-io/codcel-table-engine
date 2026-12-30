// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! The query for SUMIF, COUNTIF, AVERAGEIF, SUMIFS, COUNTIFS, AVERAGEIFS, MAXIFS and MINIFS of a
//! table: the rows counted and added up for each value of the columns with a condition, so that the
//! functions themselves still decide which values meet the conditions.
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

/// A column that a function compares with its conditions.
pub struct ConditionColumn<'a> {
    /// The column's name, quoted already.
    pub name: String,
    pub column_type: &'a ColumnType,
    /// The conditions on the column. Without any, the query keeps every value apart.
    pub conditions: &'a [Value],
}

/// The number of cells after the values in a row of [`totals_by_value_query`].
pub const TOTAL_CELLS: usize = 5;

/// The query with a row for each value of the columns together: the values, the number of rows, and
/// the number of cells of `total` that are not blank with their total, the least and the greatest.
/// `total` and `table` are quoted already. Without `total` these are 0 and NULL. When one of the cells
/// is NaN, an error, their total is too, but the least and the greatest may not be.
///
/// The rows of the result give the same count and total for the conditions as the table's do. A value
/// that is NULL is for blank cells, or for others that do the same for the column's conditions.
pub fn totals_by_value_query(
    columns: &[ConditionColumn],
    total: Option<&str>,
    table: &str,
    value_format: &ValueFormat,
) -> String {
    let (mut values, mut cells, mut groups) = (Vec::new(), Vec::new(), Vec::new());
    for (index, column) in columns.iter().enumerate() {
        let name = &column.name;
        let known: Option<Vec<Known>> = column
            .conditions
            .iter()
            .map(|condition| known(condition, value_format))
            .collect();
        let known = known.filter(|known| !known.is_empty()).unwrap_or_default();
        let value = format!("codcel_value{index}");
        if column.column_type.is_numeric() {
            let cell = double(name);
            let met: Vec<String> = known
                .iter()
                .filter_map(|known| number_met(&cell, known))
                .collect();
            cells.push(format!("{cell} AS {value}"));
            if met.is_empty() || met.len() < known.len() {
                values.push(format!("{value} AS {name}"));
                groups.push(value);
                continue;
            }
            // The least cell of those that meet the same conditions meets them too.
            values.push(format!("MIN({value}) AS {name}"));
            for (condition, met) in met.into_iter().enumerate() {
                let group = format!("codcel_met{index}_{condition}");
                cells.push(format!("{met} AS {group}"));
                groups.push(group);
            }
        } else {
            let found: Vec<String> = known
                .iter()
                .filter_map(|known| text_found(name, known))
                .collect();
            let cell =
                if !column.column_type.is_text() || found.is_empty() || found.len() < known.len() {
                    name.clone()
                } else {
                    // A cell that starts with * may be a formula's, whose text is not known here.
                    let found = found.join(" OR ");
                    format!("CASE WHEN {found} OR {name} LIKE '*%' THEN {name} END")
                };
            cells.push(format!("{cell} AS {value}"));
            values.push(format!("{value} AS {name}"));
            groups.push(value);
        }
    }
    let total = double(total.unwrap_or("NULL"));
    format!(
        "SELECT {}, {}, {}, SUM(codcel_total), MIN(codcel_total), MAX(codcel_total) \
         FROM (SELECT {}, {total} AS codcel_total FROM {table}) AS codcel_rows GROUP BY {}",
        values.join(", "),
        double("COUNT(*)"),
        double("COUNT(codcel_total)"),
        cells.join(", "),
        groups.join(", ")
    )
}

/// Whether the rows of a column of this type can be put together by value. A cell of another type
/// may be an error.
pub fn can_total_by(column_type: &ColumnType) -> bool {
    column_type.is_numeric() || column_type.is_text() || matches!(column_type, ColumnType::Boolean)
}

fn double(cell: &str) -> String {
    format!("CAST({cell} AS DOUBLE PRECISION)")
}

/// Whether the number `cell` meets a condition that compares numbers.
fn number_met(cell: &str, known: &Known) -> Option<String> {
    let Known::Number(operator, number) = known else {
        return None;
    };
    let met = format!("{cell} {operator} {}", double(&format!("'{number:e}'")));
    // #N/A is stored as NaN, which a database takes for the greatest number.
    Some(if operator.starts_with('>') {
        format!("({met} AND {cell} <= {:e})", f64::MAX)
    } else {
        met
    })
}

/// Whether the text of `column` can be equal to the value of a condition that compares text.
fn text_found(column: &str, known: &Known) -> Option<String> {
    let Known::Text(text, is_whole) = known else {
        return None;
    };
    let text = text.replace('\'', "''");
    Some(if *is_whole {
        format!("UPPER({column}) = '{text}'")
    } else {
        format!("STRPOS(UPPER({column}), '{text}') > 0")
    })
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
        let query = |column_type, conditions: &[&str], total| {
            let conditions: Vec<Value> = conditions
                .iter()
                .map(|condition| Value::String(condition.to_string()))
                .collect();
            let column = ConditionColumn {
                name: "c1".to_string(),
                column_type: &column_type,
                conditions: &conditions,
            };
            totals_by_value_query(&[column], total, "t", &ValueFormat::default())
        };
        let sql = query(ColumnType::Text, &["it's"], Some("c2"));
        assert!(sql.contains("CASE WHEN UPPER(c1) = 'IT''S' OR c1 LIKE '*%' THEN c1 END"));
        assert!(sql.contains("CAST(c2 AS DOUBLE PRECISION) AS codcel_total"));
        assert!(sql.ends_with("GROUP BY codcel_value0"));
        let sql = query(ColumnType::OnlyText, &["b*", "<>Bath"], None);
        assert!(sql.contains("STRPOS(UPPER(c1), 'B') > 0 OR UPPER(c1) = 'BATH' OR"));
        assert!(sql.contains("CAST(NULL AS DOUBLE PRECISION)"));
        let sql = query(ColumnType::Double, &[">5", "<9"], None);
        assert!(sql.contains("> CAST('5e0' AS DOUBLE PRECISION) AND"));
        assert!(sql.contains("SELECT MIN(codcel_value0) AS c1, "));
        assert!(sql.ends_with("GROUP BY codcel_met0_0, codcel_met0_1"));
        // A number is not looked for in text by its characters: "7.0" is 7.
        for (column_type, conditions) in [
            (ColumnType::Text, vec!["7"]),
            (ColumnType::Text, vec!["Bath", "7"]),
            (ColumnType::Double, vec!["x"]),
            (ColumnType::Double, vec![">5", "x"]),
            (ColumnType::Boolean, vec!["Bath"]),
            (ColumnType::Text, vec![]),
        ] {
            let sql = query(column_type, &conditions, None);
            assert!(sql.starts_with("SELECT codcel_value0 AS c1, "), "{sql}");
            assert!(sql.ends_with("GROUP BY codcel_value0"), "{sql}");
            assert!(!sql.contains("CASE"), "{sql}");
        }
    }

    #[test]
    fn several_columns_are_grouped_together() {
        let column = |name: &str, column_type, conditions| ConditionColumn {
            name: name.to_string(),
            column_type,
            conditions,
        };
        let (bath, five) = (Value::String("Bath".to_string()), Value::I32(5));
        let columns = [
            column("c1", &ColumnType::Text, std::slice::from_ref(&bath)),
            column("c2", &ColumnType::Double, std::slice::from_ref(&five)),
        ];
        let sql = totals_by_value_query(&columns, Some("c2"), "t", &ValueFormat::default());
        assert!(sql.starts_with("SELECT codcel_value0 AS c1, MIN(codcel_value1) AS c2, "));
        assert!(sql.ends_with("GROUP BY codcel_value0, codcel_met1_0"));
    }
}
