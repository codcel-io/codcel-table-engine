// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

/// Abstract column type that works across both Parquet and PostgreSQL table implementations.
/// This enum provides a common abstraction layer so that shared utilities like `condition.rs`
/// don't need to depend on datafusion-specific types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    /// Text. A cell that reads as a number may have been one: a column of numbers and text is stored
    /// as text.
    Text,
    /// Text, where every cell is known to be one. As in Excel, `7` is never equal to its `"7"`, and
    /// its cells are not in a total.
    OnlyText,
    Integer,
    BigInt,
    Float,
    Double,
    Boolean,
    Date,
    Timestamp,
    Binary,
}

impl ColumnType {
    /// Returns true if the type should not be uppercased in SQL comparisons.
    /// Only Text types should be uppercased for case-insensitive comparisons.
    pub fn is_non_text_type(&self) -> bool {
        !self.is_text()
    }

    /// Whether the cells are stored as text.
    pub fn is_text(&self) -> bool {
        matches!(self, ColumnType::Text | ColumnType::OnlyText)
    }

    /// Returns true if this column type is numeric and suitable for aggregate
    /// functions like SUM, AVG, MIN, MAX. Matches Excel behavior where these
    /// functions ignore non-numeric values.
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            ColumnType::Integer | ColumnType::BigInt | ColumnType::Float | ColumnType::Double
        )
    }
}
