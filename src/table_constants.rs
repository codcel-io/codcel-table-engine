// SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// This file is part of Codcel (https://codcel.io).
// See LICENSE-MIT and LICENSE-APACHE in the project root.

//! Constants for match modes and search modes used in XLOOKUP and XMATCH operations.
//!
//! These constants mirror the behavior of Excel's XLOOKUP and XMATCH functions,
//! providing different matching and searching strategies.

/// The lookup value that stands for a blank cell in XLOOKUP and XMATCH, whose values are passed as
/// text: a blank finds a blank cell, which an empty text does not.
pub const BLANK_LOOKUP_VALUE: &str = "\0";

/// The lookup value that an exact lookup passes for a number or a boolean in a column whose cells are
/// all text (`CodcelTable::is_only_text`): no cell is equal to it.
pub const NO_MATCH_LOOKUP_VALUE: &str = "\u{1}";

/// Exact match mode for XLOOKUP/XMATCH operations.
///
/// When used, the lookup will only return a result if an exact match is found.
/// If no exact match exists, the operation returns an error or the `if_not_found` value.
pub const X_MATCH_MODE_EXACT: i32 = 0;

/// Exact match or next smallest mode for XLOOKUP/XMATCH operations.
///
/// When used, the lookup will return an exact match if found. If no exact match exists,
/// it returns the next smallest value that is less than the lookup value.
/// The search column should be sorted in ascending order for correct results.
pub const X_MATCH_MODE_EXACT_NEXT_SMALLEST: i32 = -1;

/// Exact match or next largest mode for XLOOKUP/XMATCH operations.
///
/// When used, the lookup will return an exact match if found. If no exact match exists,
/// it returns the next largest value that is greater than the lookup value.
/// The search column should be sorted in ascending order for correct results.
pub const X_MATCH_MODE_EXACT_NEXT_LARGEST: i32 = 1;

/// Wildcard match mode for XLOOKUP/XMATCH operations.
///
/// When used, the lookup value can contain wildcard characters:
/// - `*` matches any sequence of characters
/// - `?` matches any single character
pub const X_MATCH_MODE_WILDCARD: i32 = 2;

/// Search from first to last (forward search).
///
/// The search starts from the first element and proceeds toward the last.
/// This is the default search direction.
pub const X_SEARCH_MODE_FIRST: i32 = 1;

/// Search from last to first (reverse search).
///
/// The search starts from the last element and proceeds toward the first.
/// Useful when you expect matches to be near the end of the data.
pub const X_SEARCH_MODE_REVERSE: i32 = -1;

/// Binary search that returns the first match.
///
/// Performs a binary search on sorted data. The search column must be sorted
/// in ascending order. Returns the first matching element found.
pub const X_SEARCH_MODE_BINARY_FIRST: i32 = 2;

/// Binary search that returns the last match.
///
/// Performs a binary search on sorted data. The search column must be sorted
/// in descending order. Returns the last matching element found.
pub const X_SEARCH_MODE_BINARY_LAST: i32 = -2;

/// The SQL `LIKE` pattern (with its default escape, `\`) for an Excel wildcard pattern: `*` is any
/// text, `?` is any one character, and `~` makes the character after it an ordinary one (a `~` at
/// the end is ignored). The pattern still needs its quotes escaped to go into a query.
pub fn like_pattern(excel_pattern: &str) -> String {
    let mut like = String::with_capacity(excel_pattern.len());
    let mut characters = excel_pattern.chars().peekable();
    while let Some(character) = characters.next() {
        let literal = match character {
            '*' => {
                like.push('%');
                continue;
            }
            '?' => {
                like.push('_');
                continue;
            }
            '~' => match characters.next() {
                Some(next) => next,
                None => break,
            },
            other => other,
        };
        if matches!(literal, '%' | '_' | '\\') {
            like.push('\\');
        }
        like.push(literal);
    }
    like
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns() {
        for (excel, like) in [
            ("ab*", "ab%"),
            ("a?c", "a_c"),
            ("~*a~?~~", "*a?~"),
            ("50%_\\", "50\\%\\_\\\\"),
            ("a~b~", "ab"),
            ("~a~~b", "a~b"),
        ] {
            assert_eq!(like_pattern(excel), like, "{excel}");
        }
    }
}
