// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! SQL condition building with SQL injection protection.
//!
//! This module provides types for constructing SQL WHERE clause conditions in a safe manner.
//! All user inputs are properly escaped or validated to prevent SQL injection attacks.
//!
//! # Main Types
//!
//! - [`Condition`] - Represents a complete SQL condition (lhs operator rhs)
//! - [`ConditionValue`] - Represents a value that can appear on either side of a condition
//! - [`WildcardPosition`] - Specifies wildcard placement for LIKE patterns
//!
//! # Security
//!
//! This module implements several security measures:
//! - SQL identifiers (column names) are validated against a whitelist pattern
//! - String values are escaped to prevent SQL injection
//! - Operators are validated against a whitelist of allowed SQL operators
//!
//! # Example
//!
//! ```ignore
//! use codcel_table_engine::condition::{Condition, ConditionValue};
//! use codcel_calculation_engine::value::Value;
//!
//! let lhs = ConditionValue::new_columns("name", false);
//! let rhs = ConditionValue::new_value(Value::String("John".to_string()), false);
//! let condition = Condition::new(lhs, "=", rhs);
//! ```

use crate::column_type::ColumnType;
use crate::table_functions::{BOOLEAN_MARK, NUMBER_MARK};
use codcel_calculation_engine::date_time_base::{date_time_to_excel, time_to_excel};
use codcel_calculation_engine::excel_error::err_to_box;
use codcel_calculation_engine::value::Value;
use codcel_calculation_engine::value_format::ValueFormat;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::error::Error;

/// A text that reads as a number, as a regular expression that both databases know.
const NUMBER_PATTERN: &str = "^ *[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+)([eE][+-]?[0-9]+)? *$";

/// Matches `^[a-zA-Z_][a-zA-Z0-9_]*$` without a regex, so there is no fallible
/// initialisation to unwrap in a `static`.
fn is_sql_identifier(identifier: &str) -> bool {
    let mut chars = identifier.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Validates that a string is a safe SQL identifier (column name, table name, etc.)
fn validate_sql_identifier(identifier: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
    if identifier.is_empty() {
        return Err("SQL identifier cannot be empty".into());
    }
    if !is_sql_identifier(identifier) {
        return Err(format!("Invalid SQL identifier: '{}'. Identifiers must contain only alphanumeric characters and underscores, and start with a letter or underscore.", identifier).into());
    }
    Ok(())
}

/// Escapes a string value for use in SQL queries (prevents SQL injection in string literals)
fn escape_sql_string(value: &str) -> String {
    value.replace('\'', "''")
}

/// List of allowed SQL operators for condition building
const ALLOWED_OPERATORS: &[&str] = &[
    "=", "<>", "!=", "<", "<=", ">", ">=", "LIKE", "NOT LIKE", "IN", "NOT IN", "IS", "IS NOT",
    "AND", "OR",
];

/// Validates that an operator is a safe SQL operator
fn validate_sql_operator(op: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
    let op_upper = op.to_uppercase();
    if ALLOWED_OPERATORS.iter().any(|&allowed| allowed == op_upper) {
        Ok(())
    } else {
        Err(format!(
            "Invalid SQL operator: '{}'. Allowed operators are: {:?}",
            op, ALLOWED_OPERATORS
        )
        .into())
    }
}

/// Specifies where wildcard characters should be placed in a SQL LIKE pattern.
///
/// This enum is used with [`ConditionValue::WildcardValue`] to control how
/// wildcard patterns are generated for SQL LIKE comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WildcardPosition {
    /// Append wildcard at the end (e.g., `'value%'` for prefix matching).
    End,
    /// Prepend wildcard at the start (e.g., `'%value'` for suffix matching).
    Start,
    /// Add wildcards at both ends (e.g., `'%value%'` for contains matching).
    Both,
    /// No automatic wildcard addition (wildcards in the value itself are still converted).
    None,
}

/// Represents a value that can appear on either side of a SQL condition.
///
/// This enum provides various ways to represent values in SQL conditions, including
/// literal values, column references, and SQL expressions. All variants handle
/// SQL injection prevention automatically.
///
/// # Case Sensitivity
///
/// Many variants include an `is_case_sensitive` boolean parameter:
/// - When `true`, the value or column is used as-is
/// - When `false`, the value or column is wrapped in `UPPER()` for case-insensitive comparison
#[derive(Debug, Clone)]
pub enum ConditionValue {
    /// A literal value with case sensitivity control.
    ///
    /// - First field: The [`Value`] to use in the condition
    /// - Second field: `true` for case-sensitive comparison, `false` to wrap in `UPPER()`
    Value(Value, bool),

    /// A literal value with wildcard pattern support for LIKE comparisons.
    ///
    /// - First field: The [`Value`] to use as the pattern base
    /// - Second field: `true` for case-sensitive comparison, `false` to wrap in `UPPER()`
    /// - Third field: [`WildcardPosition`] specifying where to add `%` wildcards
    ///
    /// Additionally, `*` characters in the value are converted to `%` and `?` to `_`.
    WildcardValue(Value, bool, WildcardPosition),

    /// A reference to one or more column names.
    ///
    /// - First field: Comma-separated column names (e.g., `"col1"` or `"col1, col2"`)
    /// - Second field: `true` for case-sensitive comparison, `false` to wrap in `UPPER()`
    ///
    /// Column names are validated to prevent SQL injection.
    Columns(String, bool),

    /// A SUBSTR expression on a literal value.
    ///
    /// Generates: `UPPER(SUBSTR(value, 1, length))`
    ///
    /// - First field: The [`Value`] to apply SUBSTR to
    /// - Second field: The length parameter for SUBSTR
    SubstrValue(Value, Value),

    /// A SUBSTR expression on a column.
    ///
    /// Generates: `UPPER(SUBSTR(column, 1, length))`
    ///
    /// - First field: The column name
    /// - Second field: The length parameter for SUBSTR
    SubstrColumn(String, Value),

    /// A LENGTH expression on a column.
    ///
    /// Generates: `LENGTH(column)`
    ///
    /// - First field: The column name
    LengthColumn(String),

    /// A nested condition (for building complex expressions).
    ///
    /// Allows combining conditions using AND/OR operators.
    Condition(Box<Condition>),

    /// A modulo expression on a column.
    ///
    /// Generates: `column % divisor`
    ///
    /// - First field: The column name
    /// - Second field: The divisor value
    ModColumn(String, Value),

    /// A SUBSTRING expression on a column with case sensitivity control.
    ///
    /// Generates: `SUBSTRING(column, start)` or `UPPER(SUBSTRING(column, start))`
    ///
    /// - First field: The column name
    /// - Second field: The start position
    /// - Third field: `true` for case-sensitive, `false` to wrap in `UPPER()`
    SubStringColumn(String, Value, bool),

    /// An EXTRACT expression on a column for date/time parts.
    ///
    /// Generates: `EXTRACT(part FROM column)` (e.g., `EXTRACT(HOUR FROM c2)`)
    ///
    /// - First field: The column name
    /// - Second field: The date/time part name (HOUR, MINUTE, SECOND, DAY, MONTH, YEAR)
    ExtractColumn(String, String),

    /// A column of text whose numbers and booleans are marked
    /// (see [`typed_cell`](crate::table_functions::typed_cell)), or a part of its text.
    ///
    /// A comparison of the column with a value or with a column of numbers is by type, as in
    /// Excel: any number is less than any text, and any text less than `FALSE` and `TRUE`.
    TypedColumn(String, TypedPart),
}

/// What a condition reads of a [`ConditionValue::TypedColumn`]. A number and a boolean have the
/// text that Excel gives them: `12.5`, `TRUE`.
#[derive(Debug, Clone)]
pub enum TypedPart {
    /// The cell. As text (for `LIKE`), it keeps its case when `true`.
    Cell(bool),
    /// The first characters, in upper case: `LEFT`.
    Left(Value),
    /// The characters from this one on. They keep their case when `true`.
    From(Value, bool),
    /// The number of characters: `LEN`.
    Length,
}

impl ConditionValue {
    /// Creates a new literal value condition.
    ///
    /// # Arguments
    ///
    /// * `value` - The value to use in the condition
    /// * `is_case_sensitive` - If `false`, the value will be wrapped in `UPPER()` for case-insensitive comparison
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::Value`] variant.
    pub fn new_value(value: Value, is_case_sensitive: bool) -> ConditionValue {
        // `INDEX` of a column gives its row as a list of one value.
        let value = match value {
            Value::VecValue(mut cells) | Value::OptionVecValue(Some(mut cells))
                if cells.len() == 1 =>
            {
                cells.remove(0)
            }
            value => value,
        };
        ConditionValue::Value(value, is_case_sensitive)
    }

    /// Creates a new wildcard pattern value for LIKE comparisons.
    ///
    /// # Arguments
    ///
    /// * `value` - The base value for the pattern
    /// * `is_case_sensitive` - If `false`, the pattern will be wrapped in `UPPER()`
    /// * `wildcard_position` - Where to add `%` wildcards in the pattern
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::WildcardValue`] variant. Characters `*` and `?` in the value
    /// are automatically converted to SQL wildcards `%` and `_` respectively.
    pub fn new_wildcard_value(
        value: Value,
        is_case_sensitive: bool,
        wildcard_position: WildcardPosition,
    ) -> ConditionValue {
        ConditionValue::WildcardValue(value, is_case_sensitive, wildcard_position)
    }

    /// Creates a reference to one or more columns.
    ///
    /// # Arguments
    ///
    /// * `columns` - A comma-separated list of column names
    /// * `is_case_sensitive` - If `false`, columns will be wrapped in `UPPER()`
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::Columns`] variant. Column names are validated when
    /// [`value()`](Self::value) is called to prevent SQL injection.
    pub fn new_columns(columns: &str, is_case_sensitive: bool) -> ConditionValue {
        ConditionValue::Columns(columns.to_string(), is_case_sensitive)
    }

    /// Creates a SUBSTR expression on a literal value.
    ///
    /// # Arguments
    ///
    /// * `value` - The value to apply SUBSTR to
    /// * `length` - The length parameter for the SUBSTR function
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::SubstrValue`] variant that generates `UPPER(SUBSTR(value, 1, length))`.
    pub fn new_substr_value(value: Value, length: Value) -> ConditionValue {
        ConditionValue::SubstrValue(value, length)
    }

    /// Creates a modulo expression on a column.
    ///
    /// # Arguments
    ///
    /// * `column` - The column name to apply modulo to
    /// * `divisor` - The divisor value
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::ModColumn`] variant that generates `column % divisor`.
    pub fn new_column_mod(column: &str, divisor: Value) -> ConditionValue {
        ConditionValue::ModColumn(column.to_string(), divisor)
    }

    /// Creates a SUBSTR expression on a column.
    ///
    /// # Arguments
    ///
    /// * `column` - The column name to apply SUBSTR to
    /// * `length` - The length parameter for the SUBSTR function
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::SubstrColumn`] variant that generates `UPPER(SUBSTR(column, 1, length))`.
    pub fn new_substr_columns(column: &str, length: Value) -> ConditionValue {
        ConditionValue::SubstrColumn(column.to_string(), length)
    }

    /// Creates a SUBSTRING expression on a column.
    ///
    /// # Arguments
    ///
    /// * `column` - The column name to apply SUBSTRING to
    /// * `length` - The start position for the SUBSTRING function
    /// * `is_case_sensitive` - If `false`, the result will be wrapped in `UPPER()`
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::SubStringColumn`] variant that generates
    /// `SUBSTRING(column, start)` or `UPPER(SUBSTRING(column, start))`.
    pub fn new_substring_columns(
        column: &str,
        length: Value,
        is_case_sensitive: bool,
    ) -> ConditionValue {
        ConditionValue::SubStringColumn(column.to_string(), length, is_case_sensitive)
    }

    /// Creates an EXTRACT expression on a column for date/time parts.
    ///
    /// # Arguments
    ///
    /// * `column` - The column name to extract from
    /// * `part` - The date/time part (HOUR, MINUTE, SECOND, DAY, MONTH, YEAR)
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::ExtractColumn`] variant that generates `EXTRACT(part FROM column)`.
    pub fn new_extract_column(column: &str, part: &str) -> ConditionValue {
        ConditionValue::ExtractColumn(column.to_string(), part.to_uppercase())
    }

    /// Creates a nested condition value.
    ///
    /// # Arguments
    ///
    /// * `condition` - The condition to nest
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::Condition`] variant that allows building complex expressions
    /// by combining conditions with AND/OR operators.
    pub fn new_condition(condition: Condition) -> ConditionValue {
        ConditionValue::Condition(Box::new(condition))
    }

    /// Creates a LENGTH expression on a column.
    ///
    /// # Arguments
    ///
    /// * `column` - The column name to get the length of
    ///
    /// # Returns
    ///
    /// A [`ConditionValue::LengthColumn`] variant that generates `LENGTH(column)`.
    pub fn new_column_length(column: &str) -> ConditionValue {
        ConditionValue::LengthColumn(column.to_string())
    }

    /// Creates a reference to a column of text whose numbers and booleans are marked.
    pub fn new_typed_column(column: &str, part: TypedPart) -> ConditionValue {
        ConditionValue::TypedColumn(column.to_string(), part)
    }

    /// Generates the SQL string representation of this condition value.
    ///
    /// This method converts the condition value into a SQL-safe string that can be
    /// used in a WHERE clause. All inputs are validated or escaped to prevent SQL injection.
    ///
    /// # Arguments
    ///
    /// * `column_types` - A map of column names to their types, used to determine
    ///   whether to apply `UPPER()` to non-text columns
    /// * `value_format` - Format settings for value conversion
    ///
    /// # Returns
    ///
    /// * `Ok(String)` - The SQL string representation
    /// * `Err` - If the value type is not supported or validation fails
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - An unsupported value type is used (e.g., `Bool`, `VecValue`, `None`)
    /// - A column name contains invalid characters
    /// - An invalid SQL operator is used in a nested condition
    pub fn value(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        match self {
            ConditionValue::Value(value, is_case_sensitive) => {
                match value {
                    Value::String(val) => {
                        // Escape the string value to prevent SQL injection
                        let escaped = escape_sql_string(val);
                        if *is_case_sensitive {
                            Ok(format!("'{escaped}'"))
                        } else {
                            Ok(format!("UPPER('{escaped}')"))
                        }
                    }
                    Value::OptionString(val) => {
                        match val {
                            None => Ok("''".to_string()),
                            Some(v) => {
                                // Escape the string value to prevent SQL injection
                                let escaped = escape_sql_string(v);
                                if *is_case_sensitive {
                                    Ok(format!("'{escaped}'"))
                                } else {
                                    Ok(format!("UPPER('{escaped}')"))
                                }
                            }
                        }
                    }
                    Value::OptionBool(val) => match val {
                        Some(b) => Ok(if *b {
                            "true".to_string()
                        } else {
                            "false".to_string()
                        }),
                        None => Ok("NULL".to_string()),
                    },
                    Value::VecValue(_) => {
                        Err("Vec values are not supported yet in a Condition Value".into())
                    }
                    Value::OptionVecValue(_) => {
                        Err("Option vec values are not supported yet in a Condition Value".into())
                    }
                    Value::AreaValue(value) => {
                        if value.len() == 1 {
                            if let Some(inner) = value.first() {
                                if let [val] = inner.as_slice() {
                                    let new_conditon_value =
                                        ConditionValue::new_value(val.clone(), *is_case_sensitive);
                                    let val =
                                        new_conditon_value.value(column_types, value_format)?;
                                    return Ok(val);
                                }
                            }
                        }

                        Err("Area values are not supported yet in a Condition Value".into())
                    }
                    Value::OptionAreaValue(_) => {
                        Err("Option Area values are not supported yet in a Condition Value".into())
                    }
                    Value::None => Err("None is not supported yet in a Condition Value".into()),
                    Value::F64(val) => Ok(format!("{val}")),
                    Value::I32(val) => Ok(format!("{val}")),
                    Value::Bool(val) => Ok(if *val {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }),
                    Value::OptionF64(val) => {
                        match val {
                            None => {
                                // TODO CHECK IF THIS CORRECT
                                Ok("0.0".to_string())
                            }
                            Some(v) => Ok(format!("{v}")),
                        }
                    }
                    Value::OptionI32(val) => {
                        match val {
                            None => {
                                // TODO CHECK IF THIS CORRECT
                                Ok("0".to_string())
                            }
                            Some(v) => Ok(format!("{v}")),
                        }
                    }
                    Value::ChronoDateTime(val) => {
                        Ok(date_time_to_excel(val, value_format.date_semantics())?.to_string())
                    }
                    Value::OptionChronoDateTime(value) => {
                        if let Some(value) = value {
                            Ok(date_time_to_excel(value, value_format.date_semantics())?
                                .to_string())
                        } else {
                            Err("Empty datetime is not supported in a Condition Value".into())
                        }
                    }
                    Value::OptionTime(value) => {
                        if let Some(value) = value {
                            Ok(time_to_excel(value)?.to_string())
                        } else {
                            Err("Empty time is not supported in a Condition Value".into())
                        }
                    }
                    Value::Time(val) => Ok(time_to_excel(val)?.to_string()),
                    // Every row compared with an error is that error.
                    Value::Error(e) => Err(err_to_box(*e)),
                }
            }
            ConditionValue::Columns(columns, is_case_sensitive) => {
                let columns_vec: Vec<String> =
                    columns.split(',').map(|s| s.trim().to_string()).collect();
                // Validate all column identifiers
                for col in &columns_vec {
                    validate_sql_identifier(col)?;
                }
                let is_not_upper =
                    columns_vec
                        .iter()
                        .any(|column| match column_types.get(column) {
                            Some(column_type) => is_non_upper_type(column_type),
                            None => false,
                        });
                if is_not_upper || *is_case_sensitive {
                    Ok(columns.to_string())
                } else {
                    Ok(format!("UPPER({columns})"))
                }
            }
            ConditionValue::SubstrValue(value, length) => {
                let condition_value = ConditionValue::new_value(value.clone(), false);
                let val = condition_value.value(column_types, value_format)?;
                Ok(format!(
                    "UPPER(SUBSTR({val}, 1, {:}))",
                    length.i32(value_format)?
                ))
            }
            ConditionValue::SubstrColumn(column, length) => {
                validate_sql_identifier(column)?;
                Ok(format!(
                    "UPPER(SUBSTR({column}, 1, {:}))",
                    length.i32(value_format)?
                ))
            }
            ConditionValue::LengthColumn(column) => {
                validate_sql_identifier(column)?;
                Ok(format!("LENGTH({column})"))
            }
            ConditionValue::ModColumn(column, divisor) => {
                validate_sql_identifier(column)?;
                let divisor_value = ConditionValue::new_value(divisor.clone(), false);
                let val = divisor_value.value(column_types, value_format)?;
                Ok(format!("{column} % {val}"))
            }
            // In brackets, as a nested condition is one operand: AND binds tighter than OR.
            ConditionValue::Condition(condition) => Ok(format!(
                "({})",
                condition.condition(column_types, value_format)?
            )),
            ConditionValue::SubStringColumn(column, length, is_case_sensitive) => {
                validate_sql_identifier(column)?;
                if *is_case_sensitive {
                    Ok(format!(
                        "SUBSTRING({column}, {:})",
                        length.i32(value_format)?
                    ))
                } else {
                    Ok(format!(
                        "UPPER(SUBSTRING({column}, {:}))",
                        length.i32(value_format)?
                    ))
                }
            }
            ConditionValue::ExtractColumn(column, part) => {
                const VALID_PARTS: &[&str] = &["HOUR", "MINUTE", "SECOND", "DAY", "MONTH", "YEAR"];
                if !VALID_PARTS.contains(&part.as_str()) {
                    return Err(format!(
                        "Invalid EXTRACT part: '{}'. Allowed parts are: {:?}",
                        part, VALID_PARTS
                    )
                    .into());
                }
                validate_sql_identifier(column)?;

                // Check if the column is a numeric type (Excel serial number) vs native timestamp
                let is_numeric = column_types
                    .get(column)
                    .map(|ct| ct.is_numeric())
                    .unwrap_or(false);

                if is_numeric {
                    // Column stores Excel serial numbers as float — use arithmetic extraction
                    // Excel serial: integer part = days since 1900-01-01, fractional part = time of day
                    match part.as_str() {
                        "HOUR" => Ok(format!("CAST(FLOOR(({column} - FLOOR({column})) * 24) AS INTEGER)")),
                        "MINUTE" => Ok(format!("CAST(FLOOR(MOD(({column} - FLOOR({column})) * 24, 1) * 60) AS INTEGER)")),
                        "SECOND" => Ok(format!("CAST(FLOOR(MOD(({column} - FLOOR({column})) * 1440, 1) * 60) AS INTEGER)")),
                        _ => {
                            // DAY, MONTH, YEAR require full date conversion — use EXTRACT on converted timestamp
                            // Convert Excel serial to Unix timestamp: (serial - 25569) * 86400
                            Ok(format!("EXTRACT({part} FROM CAST(({column} - 25569) * 86400 AS TIMESTAMP)"))
                        }
                    }
                } else {
                    // Native timestamp/date column — use standard EXTRACT
                    Ok(format!("EXTRACT({} FROM {})", part, column))
                }
            }
            ConditionValue::TypedColumn(column, part) => {
                validate_sql_identifier(column)?;
                // `SUBSTR` leaves out the mark.
                let text = format!(
                    "CASE WHEN {column} LIKE '{NUMBER_MARK}%' THEN SUBSTR({column}, 4) \
                     WHEN {column} LIKE '{BOOLEAN_MARK}%' THEN UPPER(SUBSTR({column}, 4)) \
                     ELSE {column} END"
                );
                Ok(match part {
                    TypedPart::Cell(true) => text,
                    TypedPart::Cell(false) => format!("UPPER({text})"),
                    TypedPart::Left(length) => {
                        format!("UPPER(SUBSTR({text}, 1, {}))", length.i32(value_format)?)
                    }
                    TypedPart::From(start, true) => {
                        format!("SUBSTRING({text}, {})", start.i32(value_format)?)
                    }
                    TypedPart::From(start, false) => {
                        format!("UPPER(SUBSTRING({text}, {}))", start.i32(value_format)?)
                    }
                    TypedPart::Length => format!("LENGTH({text})"),
                })
            }
            ConditionValue::WildcardValue(value, is_case_sensitive, wildcard_position) => {
                match value {
                    Value::String(val) => {
                        // Escape first, then apply wildcard transformations
                        let escaped = escape_sql_string(val);
                        let val = wildcard(&escaped, wildcard_position);
                        if *is_case_sensitive {
                            Ok(format!("'{val}'"))
                        } else {
                            Ok(format!("UPPER('{val}')"))
                        }
                    }
                    Value::OptionString(val) => {
                        match val {
                            None => Ok("''".to_string()),
                            Some(v) => {
                                // Escape first, then apply wildcard transformations
                                let escaped = escape_sql_string(v);
                                let v = wildcard(&escaped, wildcard_position);
                                if *is_case_sensitive {
                                    Ok(format!("'{v}'"))
                                } else {
                                    Ok(format!("UPPER('{v}')"))
                                }
                            }
                        }
                    }
                    Value::OptionBool(_) => Err(
                        "Option bool value are not supported yet in a Condition Wildcard Value"
                            .into(),
                    ),
                    Value::VecValue(_) => {
                        Err("Vec values are not supported yet in a Condition Wildcard Value".into())
                    }
                    Value::OptionVecValue(_) => Err(
                        "Option vec values are not supported yet in a Condition Wildcard Value"
                            .into(),
                    ),
                    Value::AreaValue(_) => Err(
                        "Area values are not supported yet in a Condition Wildcard Value".into(),
                    ),
                    Value::OptionAreaValue(_) => Err(
                        "Option Area values are not supported yet in a Condition Wildcard Value"
                            .into(),
                    ),
                    Value::None => {
                        Err("None is not supported yet in a Condition Wildcard Value".into())
                    }
                    Value::F64(val) => Ok(format!("{val}")),
                    Value::I32(val) => Ok(format!("{val}")),
                    Value::Bool(_) => {
                        Err("Bool value are not supported yet in a Condition Wildcard Value".into())
                    }
                    Value::OptionF64(val) => {
                        match val {
                            None => {
                                // TODO CHECK IF THIS CORRECT
                                Ok("0.0".to_string())
                            }
                            Some(v) => Ok(format!("{v}")),
                        }
                    }
                    Value::OptionI32(val) => {
                        match val {
                            None => {
                                // TODO CHECK IF THIS CORRECT
                                Ok("0".to_string())
                            }
                            Some(v) => Ok(format!("{v}")),
                        }
                    }
                    Value::ChronoDateTime(val) => {
                        Ok(date_time_to_excel(val, value_format.date_semantics())?.to_string())
                    }
                    Value::OptionChronoDateTime(value) => {
                        if let Some(value) = value {
                            Ok(date_time_to_excel(value, value_format.date_semantics())?
                                .to_string())
                        } else {
                            Err("Empty datetime is not supported in a Condition Value".into())
                        }
                    }
                    Value::OptionTime(value) => {
                        if let Some(value) = value {
                            Ok(time_to_excel(value)?.to_string())
                        } else {
                            Err("Empty time is not supported in a Condition Value".into())
                        }
                    }
                    Value::Time(val) => Ok(time_to_excel(val)?.to_string()),
                    Value::Error(e) => Err(format!(
                        "Excel error {} is not supported in a Condition Wildcard Value",
                        e.display()
                    )
                    .into()),
                }
            }
        }
    }
}

/// Represents a complete SQL condition consisting of a left-hand side, operator, and right-hand side.
///
/// This struct is used to build SQL WHERE clause conditions. The operator is validated
/// against a whitelist of allowed SQL operators to prevent SQL injection.
///
/// # Example
///
/// ```ignore
/// use codcel_table_engine::condition::{Condition, ConditionValue};
/// use codcel_calculation_engine::value::Value;
///
/// // Create: name = 'John'
/// let lhs = ConditionValue::new_columns("name", false);
/// let rhs = ConditionValue::new_value(Value::String("John".to_string()), false);
/// let condition = Condition::new(lhs, "=", rhs);
///
/// // Create: age > 18 AND name = 'John'
/// let age_lhs = ConditionValue::new_columns("age", true);
/// let age_rhs = ConditionValue::new_value(Value::I32(18), true);
/// let age_condition = Condition::new(age_lhs, ">", age_rhs);
///
/// let combined_lhs = ConditionValue::new_condition(age_condition);
/// let combined_rhs = ConditionValue::new_condition(condition);
/// let combined = Condition::new(combined_lhs, "AND", combined_rhs);
/// ```
#[derive(Debug, Clone)]
pub struct Condition {
    /// The left-hand side of the condition.
    pub lhs: ConditionValue,

    /// The SQL operator (e.g., `"="`, `"<>"`, `"LIKE"`, `"AND"`, `"OR"`).
    ///
    /// Must be one of the allowed operators: `=`, `<>`, `!=`, `<`, `<=`, `>`, `>=`,
    /// `LIKE`, `NOT LIKE`, `IN`, `NOT IN`, `IS`, `IS NOT`, `AND`, `OR`.
    pub op: String,

    /// The right-hand side of the condition.
    pub rhs: ConditionValue,

    /// Whether this is a criterion of SUMIFS and the like (see [`Condition::criterion`]).
    pub is_criterion: bool,
}

impl Condition {
    /// Creates a new condition with the given left-hand side, operator, and right-hand side.
    ///
    /// # Arguments
    ///
    /// * `lhs` - The left-hand side value of the condition
    /// * `op` - The SQL operator (e.g., `"="`, `"LIKE"`, `"AND"`)
    /// * `rhs` - The right-hand side value of the condition
    ///
    /// # Returns
    ///
    /// A new [`Condition`] instance. Note that operator validation happens when
    /// [`condition()`](Self::condition) is called, not during construction.
    pub fn new(lhs: ConditionValue, op: &str, rhs: ConditionValue) -> Condition {
        Condition {
            lhs,
            op: op.to_string(),
            rhs,
            is_criterion: false,
        }
    }

    /// Creates a criterion, as SUMIFS, COUNTIFS and the like take.
    ///
    /// It differs from [`Condition::new`], which compares as Excel's operators do, for a
    /// blank cell (NULL). An operator reads it as 0 next to a number, so `A1:A9<5` is true
    /// for it. A criterion such as `"<5"` never matches it: only `""` and `"<>something"` do.
    pub fn criterion(lhs: ConditionValue, op: &str, rhs: ConditionValue) -> Condition {
        Condition {
            is_criterion: true,
            ..Condition::new(lhs, op, rhs)
        }
    }

    /// Generates the SQL string representation of this condition.
    ///
    /// This method converts the condition into a SQL-safe string in the format
    /// `lhs op rhs`. All components are validated or escaped to prevent SQL injection.
    ///
    /// # Arguments
    ///
    /// * `column_types` - A map of column names to their types
    /// * `value_format` - Format settings for value conversion
    ///
    /// # Returns
    ///
    /// * `Ok(String)` - The SQL condition string (e.g., `"UPPER(name) = UPPER('John')"`)
    /// * `Err` - If validation fails or an unsupported value type is used
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The operator is not in the allowed list
    /// - A column name contains invalid characters
    /// - A value type is not supported
    pub fn condition(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        // Validate operator to prevent SQL injection
        validate_sql_operator(&self.op)?;

        if let Some(condition) = self.without_blank_value(column_types) {
            return condition.condition(column_types, value_format);
        }

        if let Some(sql) = self.typed_comparison(column_types, value_format)? {
            return Ok(sql);
        }

        if let Some(sql) = self.numbers_against_text(column_types)? {
            return Ok(sql);
        }

        if let Some(sql) = self.columns_with_blanks(column_types, value_format)? {
            return Ok(sql);
        }

        let lhs = self.lhs.value(column_types, value_format)?;
        let rhs = self.rhs.value(column_types, value_format)?;
        let sql = format!("{} {} {}", lhs, self.op, rhs);

        // SQL never matches a NULL, and Excel does match a blank cell.
        match self.column_matching_blanks(column_types, value_format) {
            Some(column) => Ok(format!("({sql} OR {column} IS NULL)")),
            None => Ok(sql),
        }
    }
}

/// What a function gives for a blank cell.
enum Blank {
    Text,
    Number(f64),
}

impl Condition {
    /// The condition with the value that a blank cell in it is: 0 next to a number, FALSE next to a
    /// boolean and `""` next to text. `None` without a blank cell, and for a column of text, where
    /// [`typed_comparison`](Self::typed_comparison) compares each cell by its type.
    fn without_blank_value(&self, column_types: &HashMap<String, ColumnType>) -> Option<Condition> {
        let is_value = |operand: &ConditionValue| matches!(operand, ConditionValue::Value(value, _) if is_blank(value));
        let (other, is_right) = match (is_value(&self.lhs), is_value(&self.rhs)) {
            (false, true) => (&self.lhs, true),
            (true, false) => (&self.rhs, false),
            _ => return None,
        };
        let number = Value::I32(0);
        let value = match blank_operand(other) {
            _ if self.is_criterion => number,
            Some((_, Some(Blank::Number(_)))) => number,
            Some((column, blank)) => match (blank, column_types.get(column)) {
                (Some(_), _)
                    if !matches!(other, ConditionValue::TypedColumn(_, TypedPart::Cell(_))) =>
                {
                    Value::String(String::new())
                }
                (None, Some(ColumnType::OnlyText)) => Value::String(String::new()),
                (Some(_), _) => return None,
                (None, Some(kind)) if kind.is_text() => return None,
                (None, Some(ColumnType::Boolean)) => Value::Bool(false),
                _ => number,
            },
            None => number,
        };
        let value = ConditionValue::new_value(value, false);
        let (lhs, rhs) = if is_right {
            (self.lhs.clone(), value)
        } else {
            (value, self.rhs.clone())
        };
        Some(Condition {
            lhs,
            rhs,
            ..self.clone()
        })
    }

    /// The column this condition compares with a value, when the comparison is true of a blank
    /// cell in it. A blank cell is `""` next to text, 0 next to a number and FALSE next to a
    /// boolean.
    fn column_matching_blanks(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Option<String> {
        let op = self.op.as_str();
        let (column, value, op) = match (blank_operand(&self.lhs), compared_value(&self.rhs)) {
            (Some(column), Some(value)) => (column, value, op),
            _ => {
                let value = compared_value(&self.lhs)?;
                (blank_operand(&self.rhs)?, value, reversed(op))
            }
        };
        let (name, blank) = column;
        if name.contains(',') || !column_types.contains_key(name) {
            return None;
        }

        if self.is_criterion {
            let empty = text_of(value).is_some_and(str::is_empty);
            let matches = match op {
                "=" => empty,
                "<>" | "!=" => !empty,
                _ => false,
            };
            return matches.then(|| name.to_string());
        }

        let ordering = match (blank, text_of(value), boolean_of(value)) {
            // What a function returns of a blank cell: LEN gives 0 and LEFT gives "".
            (Some(Blank::Number(number)), None, None) => {
                number.partial_cmp(&value.f64(value_format).ok()?)
            }
            (Some(Blank::Text) | None, Some(text), _) => Some("".cmp(text)),
            (None, None, Some(boolean)) => Some(false.cmp(&boolean)),
            (None, None, None) if is_number(value) => {
                0.0_f64.partial_cmp(&value.f64(value_format).ok()?)
            }
            _ => None,
        }?;
        holds(op, ordering).then(|| name.to_string())
    }

    /// The SQL that compares a column of cells of different types with a value, or with a column
    /// of numbers, by the type of each cell. `None` for another condition.
    ///
    /// Such a column is one of text. Its numbers and booleans are marked in a
    /// [`ConditionValue::TypedColumn`]. In another column of text, a cell that reads as a number is
    /// one next to a number, as the database would convert it if every cell did.
    fn typed_comparison(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        if let Some(sql) = self.comparison_with_text_alone(column_types, value_format)? {
            return Ok(Some(sql));
        }
        let is_text = |column: &str| column_types.get(column).is_some_and(ColumnType::is_text);
        let typed = |operand: &ConditionValue| match operand {
            ConditionValue::TypedColumn(column, TypedPart::Cell(_)) => {
                Some(CellTypes::marked(column))
            }
            ConditionValue::Columns(column, _) if is_text(column.trim()) => {
                Some(CellTypes::unmarked(column.trim()))
            }
            _ => None,
        };
        let (cells, other, op) = match (typed(&self.lhs), typed(&self.rhs)) {
            (Some(cells), _) => (cells, &self.rhs, self.op.as_str()),
            (None, Some(cells)) => (cells, &self.lhs, reversed(&self.op)),
            (None, None) => return Ok(None),
        };
        if !matches!(op, "=" | "<>" | "!=" | "<" | "<=" | ">" | ">=") {
            return Ok(None);
        }
        let column = &cells.column;
        validate_sql_identifier(column)?;
        let known = |ordering| if holds(op, ordering) { "TRUE" } else { "FALSE" }.to_string();
        let number = &cells.number;
        let (less, greater) = (known(Ordering::Less), known(Ordering::Greater));

        // A blank cell, a number, TRUE, FALSE and text
        let [blank, number, yes, no, text] = match other {
            ConditionValue::Value(value, is_case_sensitive) => {
                if let Some(text) = text_of(value) {
                    if !cells.is_marked && !matches!(op, "<" | "<=" | ">" | ">=") {
                        return Ok(None);
                    }
                    let escaped = escape_sql_string(text);
                    let compared = if *is_case_sensitive && !cells.is_marked {
                        format!("{column} {op} '{escaped}'")
                    } else {
                        format!("UPPER({column}) {op} UPPER('{escaped}')")
                    };
                    if !cells.is_marked {
                        // Whether a cell such as 7 is a number is not known here.
                        if self.is_criterion {
                            return Ok(None);
                        }
                        let (blank, is_boolean) = (known("".cmp(text)), &cells.is_boolean);
                        return Ok(Some(format!(
                            "CASE WHEN {} THEN {blank} WHEN {is_boolean} THEN {greater} \
                             ELSE {compared} END",
                            cells.is_blank
                        )));
                    }
                    [
                        known("".cmp(text)),
                        less,
                        greater.clone(),
                        greater,
                        compared,
                    ]
                } else if let Some(boolean) = boolean_of(value) {
                    let (yes, no) = (known(true.cmp(&boolean)), known(false.cmp(&boolean)));
                    [no.clone(), less.clone(), yes, no, less]
                } else if is_blank(value) {
                    // It is 0, FALSE or "", as the cell is.
                    let equal = known(Ordering::Equal);
                    [
                        equal.clone(),
                        format!("{number} {op} 0"),
                        greater,
                        equal,
                        format!("UPPER({column}) {op} ''"),
                    ]
                } else if is_number(value) {
                    let value = single(value).f64(value_format)?;
                    let blank = 0.0_f64.partial_cmp(&value).ok_or("Not a number")?;
                    let compared = format!("{number} {op} {value}");
                    [
                        known(blank),
                        compared,
                        greater.clone(),
                        greater.clone(),
                        greater,
                    ]
                } else {
                    return Ok(None);
                }
            }
            ConditionValue::Columns(numbers, _)
                if column_types
                    .get(numbers.trim())
                    .is_some_and(ColumnType::is_numeric) =>
            {
                validate_sql_identifier(numbers.trim())?;
                let value = format!("COALESCE({}, 0)", numbers.trim());
                let (blank, compared) =
                    (format!("0 {op} {value}"), format!("{number} {op} {value}"));
                [blank, compared, greater.clone(), greater.clone(), greater]
            }
            _ => return Ok(None),
        };
        // A criterion such as ">7" is about cells of its own type only, and "<>7" is true of others.
        let [blank, number, yes, no, text] = if self.is_criterion {
            let rest = known_other(op);
            match other {
                ConditionValue::Value(value, _) if boolean_of(value).is_some() => {
                    [rest.clone(), rest.clone(), yes, no, rest]
                }
                ConditionValue::Value(value, _) if text_of(value).is_some() => {
                    [blank, rest.clone(), rest.clone(), rest, text]
                }
                _ => [rest.clone(), number, rest.clone(), rest.clone(), rest],
            }
        } else {
            [blank, number, yes, no, text]
        };
        Ok(Some(format!(
            "CASE WHEN {} THEN {blank} WHEN {} THEN {number} WHEN {} THEN {yes} \
             WHEN {} THEN {no} ELSE {text} END",
            cells.is_blank, cells.is_number, cells.is_true, cells.is_false
        )))
    }

    /// The SQL that compares a column whose cells are all text ([`ColumnType::OnlyText`]) with a
    /// number, a boolean or a column of numbers. No text is equal to those: it is greater than any
    /// number, and less than `FALSE` and `TRUE`. `None` for another condition.
    ///
    /// A criterion does take the text `"7"` for `7` and for `"=7"`, so that one is left to
    /// [`Condition::typed_comparison`].
    fn comparison_with_text_alone(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let only_text = |operand: &ConditionValue| match operand {
            ConditionValue::Columns(column, _)
                if column_types.get(column.trim()) == Some(&ColumnType::OnlyText) =>
            {
                Some(column.trim().to_string())
            }
            _ => None,
        };
        let (column, other, op) = match (only_text(&self.lhs), only_text(&self.rhs)) {
            (Some(column), _) => (column, &self.rhs, self.op.as_str()),
            (None, Some(column)) => (column, &self.lhs, reversed(&self.op)),
            (None, None) => return Ok(None),
        };
        if !matches!(op, "=" | "<>" | "!=" | "<" | "<=" | ">" | ">=") {
            return Ok(None);
        }
        validate_sql_identifier(&column)?;
        let sql = |is_true: bool| if is_true { "TRUE" } else { "FALSE" }.to_string();

        // What the comparison is of a blank cell, and of a text
        let (blank, text) = match other {
            ConditionValue::Value(value, _) if text_of(value).is_some() => return Ok(None),
            ConditionValue::Value(value, _) => {
                let boolean = boolean_of(value);
                if self.is_criterion {
                    return Ok(match op {
                        "=" if boolean.is_none() => None,
                        _ => Some(known_other(op)),
                    });
                }
                if let Some(boolean) = boolean {
                    (sql(holds(op, false.cmp(&boolean))), Ordering::Less)
                } else if is_number(value) {
                    let value = single(value).f64(value_format)?;
                    let blank = 0.0_f64.partial_cmp(&value).ok_or("Not a number")?;
                    (sql(holds(op, blank)), Ordering::Greater)
                } else {
                    return Ok(None);
                }
            }
            ConditionValue::Columns(numbers, _)
                if column_types
                    .get(numbers.trim())
                    .is_some_and(ColumnType::is_numeric) =>
            {
                validate_sql_identifier(numbers.trim())?;
                let blank = format!("0 {op} COALESCE({}, 0)", numbers.trim());
                (blank, Ordering::Greater)
            }
            _ => return Ok(None),
        };
        Ok(Some(format!(
            "CASE WHEN {} THEN {blank} ELSE {} END",
            CellTypes::unmarked(&column).is_blank,
            sql(holds(op, text))
        )))
    }

    /// The SQL that compares two columns, either of which may hold blank cells. Two blank cells
    /// are equal, and one is `""` or 0 next to a cell that is not.
    fn columns_with_blanks(
        &self,
        column_types: &HashMap<String, ColumnType>,
        value_format: &ValueFormat,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let (ConditionValue::Columns(lhs, _), ConditionValue::Columns(rhs, _)) =
            (&self.lhs, &self.rhs)
        else {
            return Ok(None);
        };
        if !matches!(
            self.op.as_str(),
            "=" | "<>" | "!=" | "<" | "<=" | ">" | ">="
        ) {
            return Ok(None);
        }
        let blank = match (column_types.get(lhs.trim()), column_types.get(rhs.trim())) {
            (Some(lhs), Some(rhs)) if lhs.is_text() && rhs.is_text() => "''",
            (Some(lhs), Some(rhs)) if lhs.is_numeric() && rhs.is_numeric() => "0",
            _ => return Ok(None),
        };
        let lhs = self.lhs.value(column_types, value_format)?;
        let rhs = self.rhs.value(column_types, value_format)?;
        Ok(Some(format!(
            "COALESCE({lhs}, {blank}) {} COALESCE({rhs}, {blank})",
            self.op
        )))
    }

    /// The SQL that compares a column of numbers with text as Excel does. The
    /// database would convert the text to a number, and `''` has none.
    ///
    /// In Excel any number is less than any text, and a blank cell (NULL) is
    /// equal to `""` and less than other text. Text that is a number is left to
    /// the database, which finds the equal number.
    fn numbers_against_text(
        &self,
        column_types: &HashMap<String, ColumnType>,
    ) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        // `"" < c` is `c > ""`.
        let (column, text, op) = match (&self.lhs, &self.rhs) {
            (ConditionValue::Columns(column, _), ConditionValue::Value(value, _)) => {
                (column.trim(), value, self.op.as_str())
            }
            (ConditionValue::Value(value, _), ConditionValue::Columns(column, _)) => {
                (column.trim(), value, reversed(&self.op))
            }
            _ => return Ok(None),
        };
        let Some(text) = text_of(text) else {
            return Ok(None);
        };
        let numeric = column_types.get(column).is_some_and(ColumnType::is_numeric);
        if !numeric || text.trim().parse::<f64>().is_ok_and(f64::is_finite) {
            return Ok(None);
        }
        validate_sql_identifier(column)?;
        // A criterion that orders text, such as "<x", looks at text only.
        if self.is_criterion && matches!(op, "<" | "<=" | ">" | ">=") {
            return Ok(Some("FALSE".to_string()));
        }
        Ok(match (op, text.is_empty()) {
            ("=" | ">=", true) => Some(format!("{column} IS NULL")),
            ("<>" | "!=" | "<", true) => Some(format!("{column} IS NOT NULL")),
            ("<=", _) | ("<>" | "!=" | "<", false) => Some("TRUE".to_string()),
            (">", _) | ("=" | ">=", false) => Some("FALSE".to_string()),
            _ => None,
        })
    }
}

/// The SQL that tells the types of the cells of a column of text apart.
struct CellTypes {
    column: String,
    is_marked: bool,
    is_blank: String,
    is_number: String,
    is_boolean: String,
    is_true: String,
    is_false: String,
    /// The number in a cell that is one
    number: String,
}

impl CellTypes {
    fn marked(column: &str) -> CellTypes {
        CellTypes {
            column: column.to_string(),
            is_marked: true,
            is_blank: format!("{column} IS NULL"),
            is_number: format!("{column} LIKE '{NUMBER_MARK}%'"),
            is_boolean: format!("{column} LIKE '{BOOLEAN_MARK}%'"),
            is_true: format!("{column} = '{BOOLEAN_MARK}true'"),
            is_false: format!("{column} = '{BOOLEAN_MARK}false'"),
            number: format!("CAST(SUBSTR({column}, 4) AS DOUBLE PRECISION)"),
        }
    }

    fn unmarked(column: &str) -> CellTypes {
        CellTypes {
            column: column.to_string(),
            is_marked: false,
            // A blank text cell of a sheet may be stored as an empty text.
            is_blank: format!("{column} IS NULL OR {column} = ''"),
            is_number: format!("{column} ~ '{NUMBER_PATTERN}'"),
            is_boolean: format!("LOWER({column}) IN ('true', 'false')"),
            is_true: format!("LOWER({column}) = 'true'"),
            is_false: format!("LOWER({column}) = 'false'"),
            number: format!("CAST(TRIM({column}) AS DOUBLE PRECISION)"),
        }
    }
}

/// The SQL that is the number in a cell of a column of text, and NULL for another cell. For totals
/// of a column of numbers and text.
pub fn number_in_text(column: &str) -> String {
    let cells = CellTypes::unmarked(column);
    format!("CASE WHEN {} THEN {} END", cells.is_number, cells.number)
}

/// What a criterion is of a cell of another type than its own.
fn known_other(op: &str) -> String {
    if matches!(op, "<>" | "!=") {
        "TRUE"
    } else {
        "FALSE"
    }
    .to_string()
}

/// Whether `op` is true of two values in this order.
fn holds(op: &str, ordering: Ordering) -> bool {
    match op {
        "=" => ordering.is_eq(),
        "<>" | "!=" => ordering.is_ne(),
        "<" => ordering.is_lt(),
        "<=" => ordering.is_le(),
        ">" => ordering.is_gt(),
        ">=" => ordering.is_ge(),
        _ => false,
    }
}

/// The operator that compares the operands the other way round: `"" < c` is `c > ""`.
fn reversed(op: &str) -> &str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        other => other,
    }
}

/// The column an operand reads, and what the operand is for a blank cell in it: `None` when that
/// depends on what it is compared with, as it does for the cell itself.
fn blank_operand(operand: &ConditionValue) -> Option<(&str, Option<Blank>)> {
    let (column, blank) = match operand {
        ConditionValue::Columns(column, _) => (column, None),
        ConditionValue::SubstrColumn(column, _) | ConditionValue::SubStringColumn(column, _, _) => {
            (column, Some(Blank::Text))
        }
        ConditionValue::LengthColumn(column)
        | ConditionValue::ModColumn(column, _)
        | ConditionValue::TypedColumn(column, TypedPart::Length) => {
            (column, Some(Blank::Number(0.0)))
        }
        ConditionValue::TypedColumn(column, _) => (column, Some(Blank::Text)),
        ConditionValue::ExtractColumn(column, part) => {
            // A blank cell is the date 0, which Excel shows as 0 January 1900.
            let number = match part.as_str() {
                "MONTH" => 1.0,
                "YEAR" => 1900.0,
                _ => 0.0,
            };
            (column, Some(Blank::Number(number)))
        }
        _ => return None,
    };
    Some((column.trim(), blank))
}

/// The value an operand holds.
fn compared_value(operand: &ConditionValue) -> Option<&Value> {
    match operand {
        ConditionValue::Value(value, _) | ConditionValue::SubstrValue(value, _) => Some(value),
        _ => None,
    }
}

/// The only cell of a single-cell range, or the value itself.
fn single(value: &Value) -> &Value {
    match value {
        Value::AreaValue(rows) => match rows.as_slice() {
            [row] => match row.as_slice() {
                [cell] => cell,
                _ => value,
            },
            _ => value,
        },
        _ => value,
    }
}

fn boolean_of(value: &Value) -> Option<bool> {
    match single(value) {
        Value::Bool(boolean) | Value::OptionBool(Some(boolean)) => Some(*boolean),
        _ => None,
    }
}

/// Whether a value is that of a blank cell of no type.
fn is_blank(value: &Value) -> bool {
    matches!(
        single(value),
        Value::None | Value::OptionChronoDateTime(None) | Value::OptionTime(None)
    )
}

fn is_number(value: &Value) -> bool {
    matches!(
        single(value),
        Value::F64(_)
            | Value::I32(_)
            | Value::OptionF64(_)
            | Value::OptionI32(_)
            | Value::ChronoDateTime(_)
            | Value::OptionChronoDateTime(Some(_))
            | Value::Time(_)
            | Value::OptionTime(Some(_))
    )
}

/// The text a value holds, a single cell's included.
fn text_of(value: &Value) -> Option<&str> {
    match single(value) {
        Value::String(text) => Some(text),
        Value::OptionString(text) => Some(text.as_deref().unwrap_or_default()),
        _ => None,
    }
}

fn is_non_upper_type(column_type: &ColumnType) -> bool {
    column_type.is_non_text_type()
}

fn wildcard(value: &str, wildcard_position: &WildcardPosition) -> String {
    let value = match wildcard_position {
        WildcardPosition::End => &format!("{value}%"),
        WildcardPosition::Start => &format!("%{value}"),
        WildcardPosition::Both => &format!("%{value}%"),
        WildcardPosition::None => value,
    };

    let value = value.replace("*", "%");
    value.replace("?", "_")
}

#[cfg(test)]
mod tests {
    use super::{Condition, ConditionValue, TypedPart, WildcardPosition, NUMBER_PATTERN};
    use crate::column_type::ColumnType;
    use codcel_calculation_engine::value::Value;
    use codcel_calculation_engine::value_format::ValueFormat;
    use std::collections::HashMap;

    /// A fixed `ValueFormat` for the tests: the default, with no currency symbol.
    ///
    /// Spelled as `..Default::default()` rather than an exhaustive field list so
    /// that adding a field to `ValueFormat` upstream cannot break this. `Default`
    /// is a plain literal, so this still does not depend on the host locale or on
    /// `CODCEL_*` environment variables.
    fn create_value_format() -> ValueFormat {
        ValueFormat {
            currency_symbol: String::new(),
            ..Default::default()
        }
    }

    #[test]
    fn cells_of_different_types_are_compared_by_type() {
        let types = HashMap::from([
            ("n".to_string(), ColumnType::Double),
            ("m".to_string(), ColumnType::Text),
        ]);
        let sql = |lhs, op, rhs| {
            let condition = Condition::new(lhs, op, rhs);
            condition.condition(&types, &create_value_format()).unwrap()
        };
        let value = |value| ConditionValue::new_value(value, false);
        let cell = || ConditionValue::new_typed_column("m", TypedPart::Cell(false));
        let case = |blank: &str, number: &str, yes: &str, no: &str, text: &str| {
            format!(
                "CASE WHEN m IS NULL THEN {blank} WHEN m LIKE '*N*%' THEN {number} \
                 WHEN m = '*B*true' THEN {yes} WHEN m = '*B*false' THEN {no} ELSE {text} END"
            )
        };
        let number = "CAST(SUBSTR(m, 4) AS DOUBLE PRECISION)";
        assert_eq!(
            sql(cell(), "=", value(Value::I32(7))),
            case("FALSE", &format!("{number} = 7"), "FALSE", "FALSE", "FALSE")
        );
        // 7 < m
        assert_eq!(
            sql(value(Value::I32(7)), "<", cell()),
            case("FALSE", &format!("{number} > 7"), "TRUE", "TRUE", "TRUE")
        );
        assert_eq!(
            sql(cell(), "<>", value(Value::String("it's".to_string()))),
            case("TRUE", "TRUE", "TRUE", "TRUE", "UPPER(m) <> UPPER('it''s')")
        );
        assert_eq!(
            sql(cell(), "=", value(Value::Bool(false))),
            case("TRUE", "FALSE", "FALSE", "TRUE", "FALSE")
        );
        assert_eq!(
            sql(ConditionValue::new_columns("n", false), "<=", cell()),
            case(
                "0 >= COALESCE(n, 0)",
                &format!("{number} >= COALESCE(n, 0)"),
                "TRUE",
                "TRUE",
                "TRUE"
            )
        );
    }

    #[test]
    fn cells_of_a_text_column_that_are_numbers_are_compared_as_numbers() {
        let format = create_value_format();
        let types = HashMap::from([
            ("t".to_string(), ColumnType::Text),
            ("n".to_string(), ColumnType::Integer),
        ]);
        let column = || ConditionValue::new_columns("t", false);
        let value = |value| ConditionValue::new_value(value, false);
        // The results of a blank cell, a number, TRUE, FALSE and text
        let sql = |results: [&str; 5]| {
            format!(
                "CASE WHEN t IS NULL OR t = '' THEN {} WHEN t ~ '{NUMBER_PATTERN}' THEN {} \
                 WHEN LOWER(t) = 'true' THEN {} WHEN LOWER(t) = 'false' THEN {} ELSE {} END",
                results[0], results[1], results[2], results[3], results[4]
            )
        };
        let number = "CAST(TRIM(t) AS DOUBLE PRECISION)";
        let compared = |condition: Condition| condition.condition(&types, &format).unwrap();

        let over = format!("{number} > 7");
        assert_eq!(
            compared(Condition::new(column(), ">", value(Value::I32(7)))),
            sql(["FALSE", &over, "TRUE", "TRUE", "TRUE"])
        );
        // SUMIFS(..., ">7") reads numbers only, and "<>7" is true of anything else.
        assert_eq!(
            compared(Condition::criterion(column(), ">", value(Value::I32(7)))),
            sql(["FALSE", &over, "FALSE", "FALSE", "FALSE"])
        );
        let not = format!("{number} <> 7");
        assert_eq!(
            compared(Condition::criterion(column(), "<>", value(Value::I32(7)))),
            sql(["TRUE", &not, "TRUE", "TRUE", "TRUE"])
        );
        assert_eq!(
            compared(Condition::new(column(), "=", value(Value::Bool(true)))),
            sql(["FALSE", "FALSE", "TRUE", "FALSE", "FALSE"])
        );
        // `n < t` is `t > n`.
        let columns = ConditionValue::new_columns("n", false);
        assert_eq!(
            compared(Condition::new(columns, "<", column())),
            sql([
                "0 > COALESCE(n, 0)",
                &format!("{number} > COALESCE(n, 0)"),
                "TRUE",
                "TRUE",
                "TRUE"
            ])
        );
        // Text is compared as before.
        let text = || value(Value::String("x".to_string()));
        assert_eq!(
            compared(Condition::new(column(), "=", text())),
            "UPPER(t) = UPPER('x')"
        );
        assert_eq!(
            compared(Condition::criterion(column(), ">", text())),
            "UPPER(t) > UPPER('x')"
        );
    }

    #[test]
    fn numbers_are_compared_with_text_as_excel_does() {
        let types = HashMap::from([
            ("n".to_string(), ColumnType::Double),
            ("t".to_string(), ColumnType::Text),
        ]);
        let column = |name: &str| ConditionValue::new_columns(name, false);
        let text = |text: &str| ConditionValue::new_value(Value::String(text.to_string()), false);
        let sql = |c: Condition| c.condition(&types, &create_value_format()).unwrap();
        for (op, empty, other) in [
            ("=", "n IS NULL", "FALSE"),
            ("<>", "n IS NOT NULL", "TRUE"),
            ("<", "n IS NOT NULL", "TRUE"),
            ("<=", "TRUE", "TRUE"),
            (">", "FALSE", "FALSE"),
            (">=", "n IS NULL", "FALSE"),
        ] {
            assert_eq!(
                sql(Condition::new(column("n"), op, text(""))),
                empty,
                "{op}"
            );
            assert_eq!(
                sql(Condition::new(column("n"), op, text("x"))),
                other,
                "{op}"
            );
        }
        assert_eq!(
            sql(Condition::new(text(""), ">", column("n"))),
            "n IS NOT NULL"
        );
        assert_eq!(
            sql(Condition::new(column("t"), "<>", text(""))),
            "UPPER(t) <> UPPER('')"
        );
        assert_eq!(
            sql(Condition::new(column("n"), "=", text("5"))),
            "n = UPPER('5')"
        );
        let nested = Condition::new(
            ConditionValue::new_condition(Condition::new(column("n"), "<>", text(""))),
            "AND",
            ConditionValue::new_condition(Condition::new(column("t"), "=", text("a"))),
        );
        assert_eq!(sql(nested), "(n IS NOT NULL) AND (UPPER(t) = UPPER('a'))");
    }

    /// A blank cell is 0, FALSE or `""`, whichever the cell it is compared with has.
    #[test]
    fn a_blank_cell_to_compare_with_is_one_of_the_same_type() {
        let types = HashMap::from([
            ("n".to_string(), ColumnType::Double),
            ("b".to_string(), ColumnType::Boolean),
            ("t".to_string(), ColumnType::Text),
            ("o".to_string(), ColumnType::OnlyText),
        ]);
        let column = |name: &str| ConditionValue::new_columns(name, false);
        let blank = || ConditionValue::new_value(Value::None, false);
        let sql = |c: Condition| c.condition(&types, &create_value_format()).unwrap();
        assert_eq!(sql(Condition::new(column("n"), ">", blank())), "n > 0");
        assert_eq!(sql(Condition::new(blank(), "<", column("n"))), "0 < n");
        assert_eq!(
            sql(Condition::new(column("n"), "=", blank())),
            "(n = 0 OR n IS NULL)"
        );
        assert_eq!(
            sql(Condition::new(column("b"), "=", blank())),
            "(b = false OR b IS NULL)"
        );
        assert_eq!(
            sql(Condition::new(column("o"), "<>", blank())),
            "UPPER(o) <> UPPER('')"
        );
        let typed = sql(Condition::new(column("t"), "=", blank()));
        assert!(typed.contains("THEN TRUE WHEN"), "{typed}");
        assert!(typed.ends_with("ELSE UPPER(t) = '' END"), "{typed}");
    }

    /// An error in the value compared with is the result, whatever the rows hold.
    #[test]
    fn a_condition_with_an_error_is_that_error() {
        use codcel_calculation_engine::excel_error::ExcelError;
        let types = HashMap::from([("n".to_string(), ColumnType::Double)]);
        let error = ConditionValue::new_value(Value::Error(ExcelError::Na), false);
        let condition = Condition::new(ConditionValue::new_columns("n", false), "=", error);
        let result = condition.condition(&types, &create_value_format());
        assert_eq!(
            ExcelError::from_err(result.unwrap_err().as_ref()),
            ExcelError::Na
        );
    }

    #[test]
    fn a_text_alone_is_never_equal_to_a_number() {
        let types = HashMap::from([
            ("t".to_string(), ColumnType::OnlyText),
            ("n".to_string(), ColumnType::Double),
        ]);
        let sql = |condition: Condition| {
            let sql = condition.condition(&types, &ValueFormat::default());
            sql.unwrap_or_else(|e| e.to_string())
        };
        let column = |name: &str| ConditionValue::new_columns(name, false);
        let value = |value: Value| ConditionValue::new_value(value, false);
        // What the comparison is of a blank cell and of a text
        let blank_and_text = |blank: &str, text: &str| {
            format!("CASE WHEN t IS NULL OR t = '' THEN {blank} ELSE {text} END")
        };
        for (op, number, blank, text) in [
            ("=", 7, "FALSE", "FALSE"),
            ("=", 0, "TRUE", "FALSE"),
            ("<>", 7, "TRUE", "TRUE"),
            (">", 7, "FALSE", "TRUE"),
            ("<", 7, "TRUE", "FALSE"),
        ] {
            let condition = Condition::new(column("t"), op, value(Value::I32(number)));
            assert_eq!(sql(condition), blank_and_text(blank, text), "{op}{number}");
        }
        assert_eq!(
            sql(Condition::new(value(Value::I32(7)), "<", column("t"))),
            blank_and_text("FALSE", "TRUE")
        );
        assert_eq!(
            sql(Condition::new(column("t"), "=", value(Value::Bool(true)))),
            blank_and_text("FALSE", "FALSE")
        );
        assert_eq!(
            sql(Condition::new(column("t"), ">", column("n"))),
            blank_and_text("0 > COALESCE(n, 0)", "TRUE")
        );
        let text = || value(Value::String("7".to_string()));
        assert_eq!(
            sql(Condition::new(column("t"), "=", text())),
            "UPPER(t) = UPPER('7')"
        );
        // A criterion takes the text "7" for 7, but no text is over 7.
        let criterion = |op: &str| sql(Condition::criterion(column("t"), op, value(Value::I32(7))));
        assert!(criterion("=").contains("CAST(TRIM(t) AS DOUBLE PRECISION) = 7"));
        assert_eq!(criterion("<>"), "TRUE");
        assert_eq!(criterion(">"), "FALSE");
    }

    #[test]
    fn a_blank_cell_is_compared_as_excel_does() {
        let types = HashMap::from([
            ("n".to_string(), ColumnType::Double),
            ("m".to_string(), ColumnType::Integer),
            ("t".to_string(), ColumnType::Text),
            ("u".to_string(), ColumnType::Text),
            ("b".to_string(), ColumnType::Boolean),
        ]);
        let matches_blank = |condition: Condition| {
            let sql = condition.condition(&types, &ValueFormat::default());
            let sql = sql.unwrap_or_default();
            // A comparison by the type of each cell has the blank cell's result first.
            match sql.split_once("CASE WHEN ") {
                Some((_, cases)) => {
                    let (when, then) = cases.split_once(" THEN ").unwrap_or_default();
                    assert!(when.contains(" IS NULL"), "{sql}");
                    then.starts_with("TRUE ")
                }
                None => sql.contains(" IS NULL)"),
            }
        };
        let column = |name: &str| ConditionValue::new_columns(name, false);
        let value = |value: Value| ConditionValue::new_value(value, false);
        let text = |text: &str| value(Value::String(text.to_string()));

        // (column, operator, value, whether a blank cell matches, whether a criterion does)
        for (name, op, other, operator, criterion) in [
            ("t", "=", Value::String(String::new()), true, true),
            ("t", "<>", Value::String(String::new()), false, false),
            ("t", "=", Value::String("x".into()), false, false),
            ("t", "<>", Value::String("x".into()), true, true),
            ("t", "<", Value::String("x".into()), true, false),
            ("t", ">", Value::String("x".into()), false, false),
            ("n", "=", Value::I32(0), true, false),
            ("n", "<>", Value::F64(0.0), false, true),
            ("n", "<", Value::F64(3.0), true, false),
            ("n", ">", Value::F64(3.0), false, false),
            (
                "n",
                ">=",
                Value::AreaValue(vec![vec![Value::F64(-1.0)]]),
                true,
                false,
            ),
            ("b", "=", Value::Bool(false), true, false),
            ("b", "=", Value::Bool(true), false, false),
        ] {
            let plain = Condition::new(column(name), op, value(other.clone()));
            assert_eq!(matches_blank(plain), operator, "{name} {op} {other:?}");
            let sumifs = Condition::criterion(column(name), op, value(other.clone()));
            assert_eq!(
                matches_blank(sumifs),
                criterion,
                "criterion {name} {op} {other:?}"
            );
        }
        // The value first: 3 > n.
        assert!(matches_blank(Condition::new(
            value(Value::I32(3)),
            ">",
            column("n")
        )));

        let left = |op| {
            let length = Value::I32(1);
            Condition::new(
                ConditionValue::new_substr_columns("t", length.clone()),
                op,
                ConditionValue::new_substr_value(Value::String("x".into()), length),
            )
        };
        assert!(matches_blank(left("<>")));
        assert!(!matches_blank(left("=")));
        let length = ConditionValue::new_column_length("t");
        assert!(matches_blank(Condition::new(
            length,
            "=",
            value(Value::I32(0))
        )));

        let sql = |condition: Condition| {
            condition
                .condition(&types, &ValueFormat::default())
                .unwrap_or_default()
        };
        assert_eq!(
            sql(Condition::new(column("t"), "<>", column("u"))),
            "COALESCE(UPPER(t), '') <> COALESCE(UPPER(u), '')"
        );
        assert_eq!(
            sql(Condition::new(column("n"), "=", column("m"))),
            "COALESCE(n, 0) = COALESCE(m, 0)"
        );
        // Text is never a number, whichever way it sorts.
        assert_eq!(
            sql(Condition::criterion(column("n"), "<", text("x"))),
            "FALSE"
        );
    }

    #[test]
    fn nested_conditions_keep_their_brackets() {
        let is = |name: &str, number: i32| {
            Condition::new(
                ConditionValue::new_columns(name, true),
                "=",
                ConditionValue::new_value(Value::I32(number), false),
            )
        };
        let nest = |lhs, op, rhs| {
            Condition::new(
                ConditionValue::new_condition(lhs),
                op,
                ConditionValue::new_condition(rhs),
            )
        };
        let either = nest(is("a", 1), "OR", is("a", 2));
        let both = nest(is("b", 3), "AND", either);
        assert_eq!(
            both.condition(&HashMap::new(), &ValueFormat::default())
                .unwrap_or_default(),
            "(b = 3) AND ((a = 1) OR (a = 2))"
        );
    }

    #[test]
    fn test_wildcard_position_end() {
        // Test WildcardPosition::End with a string value
        let value = Value::String("test".to_string());
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::End);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test%'");
    }

    #[test]
    fn test_wildcard_position_start() {
        // Test WildcardPosition::Start with a string value
        let value = Value::String("test".to_string());
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::Start);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'%test'");
    }

    #[test]
    fn test_wildcard_position_both() {
        // Test WildcardPosition::Both with a string value
        let value = Value::String("test".to_string());
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::Both);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'%test%'");
    }

    #[test]
    fn test_wildcard_position_none() {
        // Test WildcardPosition::None with a string value
        let value = Value::String("test".to_string());
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::None);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test'");
    }

    #[test]
    fn test_wildcard_with_special_chars() {
        // Test wildcard function with special characters
        let value = Value::String("test*with?wildcards".to_string());
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::None);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test%with_wildcards'");
    }

    #[test]
    fn test_condition_value_string() {
        // Test ConditionValue::Value with a string value
        let value = Value::String("test".to_string());
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test'");
    }

    #[test]
    fn test_condition_value_string_case_insensitive() {
        // Test ConditionValue::Value with a string value and case insensitivity
        let value = Value::String("Test".to_string());
        let condition_value = ConditionValue::new_value(value, false);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER('Test')");
    }

    #[test]
    fn test_condition_value_option_string_some() {
        // Test ConditionValue::Value with Some(String)
        let value = Value::OptionString(Some("test".to_string()));
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test'");
    }

    #[test]
    fn test_condition_value_option_string_none() {
        // Test ConditionValue::Value with None
        let value = Value::OptionString(None);
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "''");
    }

    #[test]
    fn test_condition_value_f64() {
        // Test ConditionValue::Value with f64
        let value = Value::F64(42.5);
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42.5");
    }

    #[test]
    fn test_condition_value_i32() {
        // Test ConditionValue::Value with i32
        let value = Value::I32(42);
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42");
    }

    #[test]
    fn test_condition_value_option_f64_some() {
        // Test ConditionValue::Value with Some(f64)
        let value = Value::OptionF64(Some(42.5));
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42.5");
    }

    #[test]
    fn test_condition_value_option_f64_none() {
        // Test ConditionValue::Value with None for f64
        let value = Value::OptionF64(None);
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "0.0");
    }

    #[test]
    fn test_condition_value_option_i32_some() {
        // Test ConditionValue::Value with Some(i32)
        let value = Value::OptionI32(Some(42));
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42");
    }

    #[test]
    fn test_condition_value_option_i32_none() {
        // Test ConditionValue::Value with None for i32
        let value = Value::OptionI32(None);
        let condition_value = ConditionValue::new_value(value, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "0");
    }

    #[test]
    fn test_condition_value_columns() {
        // Test ConditionValue::Columns
        let condition_value = ConditionValue::new_columns("column1", true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "column1");
    }

    #[test]
    fn test_condition_value_columns_case_insensitive() {
        // Test ConditionValue::Columns with case insensitivity
        let condition_value = ConditionValue::new_columns("column1", false);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER(column1)");
    }

    #[test]
    fn test_condition_value_columns_with_non_upper_type() {
        // Test ConditionValue::Columns with a non-Text column type
        let condition_value = ConditionValue::new_columns("column1", false);

        let mut column_types = HashMap::new();
        // Use a different ColumnType that's not Text
        column_types.insert("column1".to_string(), ColumnType::Date);
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "column1");
    }

    #[test]
    fn test_condition_value_substr_value() {
        // Test ConditionValue::SubstrValue
        let value = Value::String("test".to_string());
        let length = Value::I32(2);
        let condition_value = ConditionValue::new_substr_value(value, length);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER(SUBSTR(UPPER('test'), 1, 2))");
    }

    #[test]
    fn test_condition_value_substr_column() {
        // Test ConditionValue::SubstrColumn
        let length = Value::I32(2);
        let condition_value = ConditionValue::new_substr_columns("column1", length);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER(SUBSTR(column1, 1, 2))");
    }

    #[test]
    fn test_condition_value_length_column() {
        // Test ConditionValue::LengthColumn
        let condition_value = ConditionValue::new_column_length("column1");

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "LENGTH(column1)");
    }

    #[test]
    fn test_condition_value_mod_column() {
        // Test ConditionValue::ModColumn
        let divisor = Value::I32(5);
        let condition_value = ConditionValue::new_column_mod("column1", divisor);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "column1 % 5");
    }

    #[test]
    fn test_condition_value_substring_column_case_sensitive() {
        // Test ConditionValue::SubStringColumn with case sensitivity
        let length = Value::I32(2);
        let condition_value = ConditionValue::new_substring_columns("column1", length, true);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "SUBSTRING(column1, 2)");
    }

    #[test]
    fn test_condition_value_substring_column_case_insensitive() {
        // Test ConditionValue::SubStringColumn with case insensitivity
        let length = Value::I32(2);
        let condition_value = ConditionValue::new_substring_columns("column1", length, false);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER(SUBSTRING(column1, 2))");
    }

    #[test]
    fn test_condition_value_condition() {
        // Test ConditionValue::Condition
        let lhs = ConditionValue::new_value(Value::String("test".to_string()), true);
        let rhs = ConditionValue::new_value(Value::I32(42), true);
        let condition = Condition::new(lhs, "=", rhs);
        let condition_value = ConditionValue::new_condition(condition);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "('test' = 42)");
    }

    #[test]
    fn test_condition_struct() {
        // Test Condition struct
        let lhs = ConditionValue::new_value(Value::String("test".to_string()), true);
        let rhs = ConditionValue::new_value(Value::I32(42), true);
        let condition = Condition::new(lhs, "=", rhs);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition.condition(&column_types, &value_format).unwrap();
        assert_eq!(result, "'test' = 42");
    }

    #[test]
    fn test_condition_with_complex_values() {
        // Test Condition with more complex values
        let lhs = ConditionValue::new_columns("column1", false);
        let rhs =
            ConditionValue::new_substr_value(Value::String("test".to_string()), Value::I32(2));
        let condition = Condition::new(lhs, "LIKE", rhs);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition.condition(&column_types, &value_format).unwrap();
        assert_eq!(
            result,
            "UPPER(column1) LIKE UPPER(SUBSTR(UPPER('test'), 1, 2))"
        );
    }

    #[test]
    fn test_error_cases() {
        // Test error cases for unsupported value types
        let column_types = HashMap::new();
        let value_format = create_value_format();

        // Test Bool value - now supported
        let value = Value::Bool(true);
        let condition_value = ConditionValue::new_value(value, true);
        let result = condition_value.value(&column_types, &value_format);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "true");

        // Test OptionBool value - now supported
        let value = Value::OptionBool(Some(true));
        let condition_value = ConditionValue::new_value(value, true);
        let result = condition_value.value(&column_types, &value_format);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "true");

        // Test VecValue
        let value = Value::VecValue(vec![]);
        let condition_value = ConditionValue::new_value(value, true);
        let result = condition_value.value(&column_types, &value_format);
        assert!(result.is_err());

        // Test None value
        let value = Value::None;
        let condition_value = ConditionValue::new_value(value, true);
        let result = condition_value.value(&column_types, &value_format);
        assert!(result.is_err());
    }

    #[test]
    fn test_wildcard_value_with_different_types() {
        let column_types = HashMap::new();
        let value_format = create_value_format();

        // Test with F64
        let value = Value::F64(42.5);
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::End);
        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42.5");

        // Test with I32
        let value = Value::I32(42);
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::End);
        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42");

        // Test with OptionF64
        let value = Value::OptionF64(Some(42.5));
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::End);
        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42.5");

        // Test with OptionI32
        let value = Value::OptionI32(Some(42));
        let condition_value =
            ConditionValue::new_wildcard_value(value, true, WildcardPosition::End);
        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "42");
    }

    #[test]
    fn test_multiple_columns() {
        // Test with multiple columns
        let condition_value = ConditionValue::new_columns("column1, column2", false);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "UPPER(column1, column2)");

        // Test with mixed column types
        let mut column_types = HashMap::new();
        column_types.insert("column1".to_string(), ColumnType::Date);
        column_types.insert("column2".to_string(), ColumnType::Text);

        let result = condition_value.value(&column_types, &value_format).unwrap();
        assert_eq!(result, "column1, column2");
    }

    #[test]
    fn a_list_of_one_value_is_that_value() {
        let column = ConditionValue::new_columns("c2", false);
        let list = |cells| ConditionValue::new_value(Value::VecValue(cells), false);
        let sql = |value| {
            Condition::new(column.clone(), "=", value)
                .condition(&HashMap::new(), &create_value_format())
        };
        assert_eq!(sql(list(vec![Value::I32(12)])).unwrap(), "UPPER(c2) = 12");
        assert!(sql(list(vec![Value::I32(12), Value::I32(13)])).is_err());
    }

    #[test]
    fn test_nested_conditions() {
        // Test nested conditions
        let inner_lhs = ConditionValue::new_value(Value::String("inner_test".to_string()), true);
        let inner_rhs = ConditionValue::new_value(Value::I32(10), true);
        let inner_condition = Condition::new(inner_lhs, "<", inner_rhs);

        let lhs = ConditionValue::new_condition(inner_condition);
        let rhs = ConditionValue::new_value(Value::Bool(true), true);

        let outer_condition = Condition::new(lhs, "AND", rhs);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        // Bool is now supported, so this should succeed
        let result = outer_condition.condition(&column_types, &value_format);
        assert!(result.is_ok());
    }

    #[test]
    fn test_complex_condition_chain() {
        // Test a more complex chain of conditions
        let c1_lhs = ConditionValue::new_columns("column1", false);
        let c1_rhs = ConditionValue::new_value(Value::String("value1".to_string()), false);
        let condition1 = Condition::new(c1_lhs, "=", c1_rhs);

        let c2_lhs = ConditionValue::new_columns("column2", true);
        let c2_rhs = ConditionValue::new_value(Value::I32(42), true);
        let condition2 = Condition::new(c2_lhs, ">", c2_rhs);

        let c3_lhs = ConditionValue::new_condition(condition1);
        let c3_rhs = ConditionValue::new_condition(condition2);
        let condition3 = Condition::new(c3_lhs, "OR", c3_rhs);

        let column_types = HashMap::new();
        let value_format = create_value_format();

        let result = condition3.condition(&column_types, &value_format).unwrap();
        assert_eq!(
            result,
            "(UPPER(column1) = UPPER('value1')) OR (column2 > 42)"
        );
    }
}
