// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! Type definitions for custom table functions.
//!
//! This module provides type aliases for defining custom functions that can be
//! invoked during table operations. These functions allow extending table
//! functionality with custom logic.

use codcel_calculation_engine::input::Input;
use codcel_calculation_engine::value::Value;
use std::collections::HashMap;
use std::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Starts the text of a number in a table column of text: `*N*7`.
pub const NUMBER_MARK: &str = "*N*";
/// Starts the text of a boolean in a table column of text: `*B*true`.
pub const BOOLEAN_MARK: &str = "*B*";

/// The number or the boolean that `text`, a cell of a column of text, stands for.
///
/// A table column has one type. One that holds both text and numbers is a column of text, where
/// these marks tell the number 7 from the text "7". `None` for any other text.
pub fn typed_cell(text: &str) -> Option<Value> {
    if let Some(number) = text.strip_prefix(NUMBER_MARK) {
        return number.parse().map(Value::F64).ok();
    }
    text.strip_prefix(BOOLEAN_MARK)?
        .parse()
        .map(Value::Bool)
        .ok()
}

/// The cell of a column that holds numbers or booleans as well as text, and so is a column of text
/// without marks. A number is one only when it is written as a number is, so `"007"` stays text.
///
/// The table says which columns those are: in a column of text only, `"7"` is text.
pub fn mixed_cell(text: &str) -> Value {
    match text {
        "" => return Value::None,
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && !(digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(|b| *b != b'.'));
    match text.parse::<f64>() {
        Ok(number) if is_plain => Value::F64(number),
        _ => Value::String(text.to_string()),
    }
}

/// Collection of named table functions (both regular and parameterized).
///
/// This struct holds optional maps of function names to their implementations.
/// Regular functions (`functions`) are looked up by name from `*F*name` markers
/// in parquet data. Parameterized functions (`param_functions`) are looked up
/// from `*P*name:const1:const2:...` markers where constants are parsed and
/// passed as `Vec<Value>` parameters.
///
/// # Example
///
/// ```ignore
/// use std::collections::HashMap;
/// use codcel_table_engine::table_functions::{TableFunctions, TableFunctionType};
///
/// let mut functions: HashMap<String, TableFunctionType> = HashMap::new();
/// // Add custom functions to the map...
/// let table_functions = TableFunctions {
///     functions: Some(functions),
///     param_functions: None,
/// };
/// ```
pub struct TableFunctions {
    pub functions: Option<HashMap<String, TableFunctionType>>,
    pub param_functions: Option<HashMap<String, ParamTableFunctionType>>,
}

impl TableFunctions {
    pub fn none() -> Self {
        TableFunctions {
            functions: None,
            param_functions: None,
        }
    }
}

/// Function signature for async table functions.
///
/// This type alias defines the signature for custom table functions that can be
/// registered and invoked during table operations. Functions receive an [`Arc<Input>`]
/// containing the calculation context and return a pinned, boxed future that
/// resolves to a [`Result<Value, Box<dyn Error + Send + Sync>>`].
pub type TableFunctionType =
    fn(
        Arc<Input>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Box<dyn Error + Send + Sync>>> + Send>>;

/// Function signature for parameterized async table functions.
///
/// Similar to [`TableFunctionType`] but also receives a `Vec<Value>` of parameters
/// that were extracted from the parquet cell's `*P*` marker string. This allows a
/// single function template to handle many structurally identical formulas that
/// differ only in their constant values.
pub type ParamTableFunctionType =
    fn(
        Arc<Input>,
        Vec<Value>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Box<dyn Error + Send + Sync>>> + Send>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_cell_has_its_own_type() {
        assert!(matches!(typed_cell("*N*7"), Some(Value::F64(n)) if n == 7.0));
        assert!(matches!(typed_cell("*N*-2.5"), Some(Value::F64(n)) if n == -2.5));
        assert!(matches!(typed_cell("*N*45000.0"), Some(Value::F64(n)) if n == 45000.0));
        assert!(matches!(typed_cell("*B*true"), Some(Value::Bool(true))));
        assert!(matches!(typed_cell("*B*false"), Some(Value::Bool(false))));
    }

    #[test]
    fn a_cell_of_a_mixed_column_has_the_type_it_is_written_as() {
        for (text, number) in [
            ("7", 7.0),
            ("-2.5", -2.5),
            ("0", 0.0),
            ("0.5", 0.5),
            ("45000.0", 45000.0),
        ] {
            assert!(
                matches!(mixed_cell(text), Value::F64(n) if n == number),
                "{text}"
            );
        }
        assert!(matches!(mixed_cell("true"), Value::Bool(true)));
        assert!(matches!(mixed_cell("false"), Value::Bool(false)));
        assert!(matches!(mixed_cell(""), Value::None));
        for text in [
            "007", "x", "1e5", "-", ".", "1.2.3", "NaN", "inf", "TRUE", " 7", "+7",
        ] {
            assert!(
                matches!(mixed_cell(text), Value::String(t) if t == text),
                "{text}"
            );
        }
    }

    #[test]
    fn other_text_stays_text() {
        for text in [
            "7",
            "true",
            "",
            "*N*",
            "*N*x",
            "*B*7",
            "*F*name",
            "*P*name:7",
        ] {
            assert!(typed_cell(text).is_none(), "{text}");
        }
    }
}
