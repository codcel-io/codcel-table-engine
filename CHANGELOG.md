<!--
SPDX-FileCopyrightText: Copyright (c) 2026 Codcel
SPDX-License-Identifier: MIT OR Apache-2.0
-->

# Changelog

## 0.2.2 (unreleased)

### Fixed

- A condition takes a blank cell as the value to compare with: `FILTER(A:A,B:B>C1)` with a blank `C1` was `#VALUE!`. It
  is 0, `FALSE` or `""`, whichever the other cell has. An error as the value is the result, not `#VALUE!`.
- A column of numbers compared with text follows Excel: `FILTER(B:B, B:B<>"")`
  keeps the numbers and `B:B=""` finds the blank cells. Both found no rows.
- A condition takes a list of one value, which `INDEX` gives:
  `FILTER(B:B, B:B=INDEX(B:B,3))` failed.
- Conditions combined in a condition keep their brackets:
  `(A:A="x")*((B:B>1)+(C:C>1))` was read as `(A AND B) OR C`.
- A blank cell in a condition is 0, `""` or `FALSE`, as in Excel: `B:B=0` and
  `B:B<3` find it, `B:B<>0` does not.
- A condition on a column of text (`ConditionValue::Columns` with `ColumnType::Text`) compares each
  cell by its type, as Excel does: a cell that looks like a number is one. A numeric condition was a
  cast error when the column had a text.
- `AVERAGE` over several columns of whole numbers is no longer rounded down.
- A condition on text such as `nan`, `inf` or `infinity` compares text. It was read as a number.

### Added

- `SqlModifiers::arranged`, which does the `SORT` and `UNIQUE` of a query's rows as Excel does, with
  `sorts_in_query` and `limits_in_query` for what the query still does itself.
- `CodcelTable::totals_by_value`, the rows of a table counted and added up for each value of one or more
  columns, for `SUMIF`, `COUNTIF`, `AVERAGEIF`, `SUMIFS`, `COUNTIFS`, `AVERAGEIFS`, `MAXIFS` and
  `MINIFS`, and `value_totals::totals_by_value_query`, its SQL. An engine without it returns `None`.
- `ColumnType::OnlyText`, a column whose cells are all text. A number or a boolean is not equal to any
  of them, as in Excel: the text `"7"` is not 7. A criterion (`SUMIF(A:A,7)`) still finds it.
  `ColumnType::is_text` is true of both types of text.
- `CodcelTable::is_only_text` tells whether a column is one, and `NO_MATCH_LOOKUP_VALUE` is what an exact
  lookup of a number passes for it.
- `ConditionValue::TypedColumn`, a column of text with marked numbers and booleans, which a
  condition compares by the type of each cell, as Excel does.
- `table_functions::typed_cell` and its marks `*N*` and `*B*`, for a number or a
  boolean in a column of text.
- `table_functions::mixed_cell`, the value of a cell in a column of text that has numbers or
  booleans in it, and `condition::number_in_text`, the SQL for its number.
- `Condition::criterion`, a condition with the rules of `SUMIFS` and `COUNTIFS`,
  where a blank cell matches only `""` and `<>` conditions.
- `SqlAggregate::CountNumbers`, a count without the blank cells (`COUNT`).
  `Count` still counts rows.
- `SqlAggregate::AverageOfRows`, an average with blank cells as 0, for
  `SUMPRODUCT(...)/SUMPRODUCT(...)`.
- `SqlAggregate::of_no_rows` and `of_no_numbers`, Excel's total of a `FILTER` that
  keeps no rows, or rows without a number. `Condition` can be cloned.
- `BLANK_LOOKUP_VALUE`, the lookup value that stands for a blank cell in `XLOOKUP`
  and `XMATCH`.
- `row_match::match_in_row`, `XMATCH` along a row of a table, and
  `row_match::approximate_match_in_row`, `MATCH` with match type 1 or -1.
- `like_pattern`, the SQL `LIKE` pattern for an Excel wildcard pattern.

## 0.2.1 - 2026-12-21

Requires `codcel-calculation-engine` 0.2.1.

Released together with the other Codcel engines. No changes.

## 0.2.0 - 2026-12-13

Requires `codcel-calculation-engine` 0.2.0.

### Changed

- Depends on `codcel-calculation-engine` 0.2.0. The `CodcelTable` trait is
  unchanged.
- Dependencies updated for security advisories.

## 0.1.10

Requires `codcel-calculation-engine` 0.1.10.

### Breaking

- **Follows the calculation engine's move to `DateSemantics`.** Date criteria
  are converted with `ValueFormat::date_semantics()` rather than the raw
  `allow_lotus_1_2_3_1900_date_bug` flag. Implementations of `CodcelTable` that
  call `date_time_to_excel` themselves need the same change; see the
  calculation engine's changelog.

### Changed

- **The crate denies `clippy::unwrap_used`, `clippy::expect_used` and
  `clippy::panic`**, and production code contains none of them.
- SQL identifier validation in criteria no longer goes through a lazily
  compiled regex, so there is no fallible initialisation left in a `static`.
  Accepted identifiers are unchanged: `^[a-zA-Z_][a-zA-Z0-9_]*$`.
