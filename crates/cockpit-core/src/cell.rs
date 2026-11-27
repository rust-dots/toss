//! Cell identifier: `C01-01` .. `C10-10`, i.e. 10 categories x 10 cells = 100
//! heatmap cells.
//!
//! The row (`C01`..`C10`) maps to the master source table in the design doc;
//! the column (`01`..`10`) maps to the 10 sub-categories inside each window.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Errors produced when parsing or building a [`CellId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CellIdError {
    /// Input does not match the `C<row>-<col>` shape.
    #[error("invalid cell id format: {0} (expected `C01-01`..`C10-10`)")]
    Format(String),
    /// Row or column is out of the 1..=10 range.
    #[error("cell index out of range in `{0}`: row and col must be 1..=10")]
    Range(String),
}

/// Row index, 1..=10 (`C01`..`C10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Row(u8);

/// Column index, 1..=10 (`01`..`10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Col(u8);

impl Row {
    /// Valid rows are 1..=10.
    pub const MIN: u8 = 1;
    /// Valid rows are 1..=10.
    pub const MAX: u8 = 10;

    /// Builds a row if `n` is within 1..=10.
    pub fn new(n: u8) -> Option<Self> {
        (Self::MIN..=Self::MAX).contains(&n).then_some(Self(n))
    }

    /// Row number, 1..=10.
    pub fn get(self) -> u8 {
        self.0
    }
}

impl Col {
    /// Valid columns are 1..=10.
    pub const MIN: u8 = 1;
    /// Valid columns are 1..=10.
    pub const MAX: u8 = 10;

    /// Builds a column if `n` is within 1..=10.
    pub fn new(n: u8) -> Option<Self> {
        (Self::MIN..=Self::MAX).contains(&n).then_some(Self(n))
    }

    /// Column number, 1..=10.
    pub fn get(self) -> u8 {
        self.0
    }
}

/// A heatmap cell identifier in the `C<row>-<col>` form, e.g. `C03-01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CellId {
    row: Row,
    col: Col,
}

impl CellId {
    /// Builds a cell id from row and column numbers, 1..=10 each.
    pub fn new(row: u8, col: u8) -> Option<Self> {
        Some(Self {
            row: Row::new(row)?,
            col: Col::new(col)?,
        })
    }

    /// Row number, 1..=10.
    pub fn row(self) -> u8 {
        self.row.get()
    }

    /// Column number, 1..=10.
    pub fn col(self) -> u8 {
        self.col.get()
    }

    /// 0-based flat index into a 100-slot array (row-major).
    pub fn flat_index(self) -> usize {
        ((self.row.get() - 1) as usize) * 10 + (self.col.get() - 1) as usize
    }

    /// Builds a cell id from a 0-based flat index (row-major).
    pub fn from_flat_index(index: usize) -> Option<Self> {
        if index >= 100 {
            return None;
        }
        Self::new((index / 10) as u8 + 1, (index % 10) as u8 + 1)
    }

    /// All 100 cell ids, row-major order (`C01-01` .. `C10-10`).
    pub fn all() -> impl Iterator<Item = CellId> {
        (0..100).map(|i| {
            // from_flat_index cannot fail for i < 100.
            Self::from_flat_index(i).expect("index < 100")
        })
    }
}

impl fmt::Display for CellId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "C{:02}-{:02}", self.row.get(), self.col.get())
    }
}

impl FromStr for CellId {
    type Err = CellIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || CellIdError::Format(s.to_string());
        let (row_part, col_part) = s
            .strip_prefix('C')
            .and_then(|rest| rest.split_once('-'))
            .ok_or_else(invalid)?;
        let row = row_part.parse::<u8>().map_err(|_| invalid())?;
        let col = col_part.parse::<u8>().map_err(|_| invalid())?;
        Self::new(row, col).ok_or_else(|| CellIdError::Range(s.to_string()))
    }
}

/// Category window label such as `C01` .. `C10`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Category(Row);

impl Category {
    /// Builds a category from a row number, 1..=10.
    pub fn new(row: u8) -> Option<Self> {
        Row::new(row).map(Self)
    }

    /// Category row number, 1..=10.
    pub fn row(self) -> u8 {
        self.0.get()
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "C{:02}", self.0.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn parses_valid_ids() {
        let id: CellId = "C01-01".parse().unwrap();
        assert_eq!(id, CellId::new(1, 1).unwrap());
        let id: CellId = "C10-10".parse().unwrap();
        assert_eq!(id, CellId::new(10, 10).unwrap());
        let id: CellId = "C03-07".parse().unwrap();
        assert_eq!(id.row(), 3);
        assert_eq!(id.col(), 7);
    }

    #[test]
    fn rejects_invalid_ids() {
        assert!("C00-01".parse::<CellId>().is_err());
        assert!("C11-01".parse::<CellId>().is_err());
        assert!("C03-00".parse::<CellId>().is_err());
        assert!("C03-11".parse::<CellId>().is_err());
        assert!("c03-07".parse::<CellId>().is_err());
        assert!("C037".parse::<CellId>().is_err());
        assert!("D03-07".parse::<CellId>().is_err());
        assert!("C03_07".parse::<CellId>().is_err());
        assert!("".parse::<CellId>().is_err());
    }

    #[test]
    fn round_trips_display() {
        for id in CellId::all() {
            let parsed: CellId = id.to_string().parse().unwrap();
            assert_eq!(parsed, id);
        }
    }

    #[test]
    fn flat_index_round_trip() {
        for i in 0..100 {
            let id = CellId::from_flat_index(i).unwrap();
            assert_eq!(id.flat_index(), i);
        }
        assert!(CellId::from_flat_index(100).is_none());
    }

    #[test]
    fn all_yields_exactly_100_unique_cells() {
        let ids: HashSet<CellId> = CellId::all().collect();
        assert_eq!(ids.len(), 100);
        assert_eq!(CellId::all().next(), Some(CellId::new(1, 1).unwrap()));
        assert_eq!(CellId::all().last(), Some(CellId::new(10, 10).unwrap()));
    }
}
