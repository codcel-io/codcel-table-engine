// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! MATCH and XMATCH along a row of a table.
//!
//! A row's cells come from columns of different types, so no query searches them: the table reads
//! the row and the calculation engine finds the cell, as it does when there is no table.

use crate::table_constants::BLANK_LOOKUP_VALUE;
use codcel_calculation_engine::lookup_and_reference::codcel_x_match::codcel_x_match;
use codcel_calculation_engine::lookup_and_reference::lookup_match::{
    approximate_order, approximate_position,
};
use codcel_calculation_engine::value::Value;
use codcel_calculation_engine::value_format::ValueFormat;

/// The 1-based position of `lookup_value` in the cells of a row, with the match and search modes of
/// XMATCH. `None` when there is no such cell.
pub fn match_in_row(
    lookup_value: &str,
    cells: Vec<Value>,
    match_mode: Option<i32>,
    search_mode: Option<i32>,
    value_format: &ValueFormat,
) -> Option<i32> {
    let lookup_value = if lookup_value == BLANK_LOOKUP_VALUE {
        Value::None
    } else {
        typed_value(lookup_value, &value_format.decimal_separator)
    };
    codcel_x_match(lookup_value, typed_cells(cells), match_mode, search_mode).ok()
}

/// The 1-based position that an approximate MATCH or HLOOKUP finds in the cells of a row, which need
/// not be sorted: match type 1, or -1 when `descending`.
pub fn approximate_match_in_row(
    lookup_value: &str,
    cells: Vec<Value>,
    descending: bool,
    value_format: &ValueFormat,
) -> Option<i32> {
    let lookup_value = typed_value(lookup_value, &value_format.decimal_separator);
    let cells = typed_cells(cells);
    let order = |index: usize| approximate_order(cells.get(index)?, &lookup_value);
    let index = approximate_position(cells.len(), cells.len(), descending, order)?;
    i32::try_from(index + 1).ok()
}

fn typed_cells(cells: Vec<Value>) -> Vec<Value> {
    let typed_cell = |cell| match cell {
        Value::String(text) | Value::OptionString(Some(text)) => typed_value(&text, "."),
        cell => cell,
    };
    cells.into_iter().map(typed_cell).collect()
}

/// The value a text stands for. A lookup value arrives as text, and a column that holds both
/// numbers and text stores its numbers as text.
pub fn typed_value(text: &str, decimal_separator: &str) -> Value {
    let number = text.replace(decimal_separator, ".").parse::<f64>();
    match number {
        Ok(number) if number.is_finite() => Value::F64(number),
        _ if text.eq_ignore_ascii_case("true") => Value::Bool(true),
        _ if text.eq_ignore_ascii_case("false") => Value::Bool(false),
        _ => Value::String(text.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Excel's results (codcel-tests/approximate-lookups, `WideMatch...`).
    #[test]
    fn approximate_matches_need_no_order() {
        let format = ValueFormat::from_language("en-US");
        let row = |cells: &str| -> Vec<Value> {
            cells
                .split(' ')
                .map(|cell| Value::String(cell.to_string()))
                .collect()
        };
        let mut any: Vec<Value> = row("40 10 60 5 - 30 80 20");
        any[4] = Value::None;
        let find = |value: &str| approximate_match_in_row(value, any.clone(), false, &format);
        assert_eq!(find("35"), Some(6));
        assert_eq!(find("1E+99"), Some(8));
        assert_eq!(find("1"), None);
        let down: Vec<Value> = row("90 70 70 50 40 40 20 5");
        let found = approximate_match_in_row("30", down, true, &format);
        assert_eq!(found, Some(6));
    }

    /// Excel's results (codcel-tests/crud-rows).
    #[test]
    fn nearest_cells_are_excel_s() {
        let format = ValueFormat::from_language("en-US");
        let find = |value: &str, cells: &[i32], match_mode, search_mode| {
            let cells = cells.iter().map(|cell| Value::I32(*cell)).collect();
            match_in_row(value, cells, Some(match_mode), Some(search_mode), &format)
        };
        assert_eq!(find("25", &[10, 20, 30, 40], 0, 1), None);
        assert_eq!(find("25", &[10, 20, 30, 40], -1, 1), Some(2));
        assert_eq!(find("25", &[10, 20, 30, 40], 1, 1), Some(3));
        assert_eq!(find("25", &[40, 10, 60, 20], -1, 1), Some(4));
        assert_eq!(find("25", &[40, 10, 60, 20], 1, 1), Some(1));
        assert_eq!(find("25", &[20, 30, 20, 30], -1, -1), Some(3));
        assert_eq!(find("25", &[20, 30, 20, 30], 1, -1), Some(4));
        assert_eq!(find("1", &[40, 10, 60, 20], -1, 1), None);
        assert_eq!(find("99", &[40, 10, 60, 20], 1, 1), None);
        // Text comes after all numbers.
        let mixed = vec![Value::String("Ann".to_string()), Value::I32(40)];
        let after = match_in_row("99", mixed.clone(), Some(1), None, &format);
        assert_eq!(after, Some(1));
        assert_eq!(match_in_row("an*", mixed, Some(2), None, &format), Some(1));
        let blank = vec![Value::I32(0), Value::None];
        let found = match_in_row(BLANK_LOOKUP_VALUE, blank, None, None, &format);
        assert_eq!(found, Some(2));
    }
}
