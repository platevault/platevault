// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The size budget of one list reply (moved from `lib.rs`).

use serde::Serialize;

use crate::Result;

/// The most bytes one list reply carries as JSON, its `next` cursor included.
/// Each row is counted with the cursor the reply would end on if it stopped
/// there, so the reply never passes this. A page always holds one row, so a
/// walk moves on: a row that alone is larger than the budget goes on a page of
/// its own, and that reply is the one exception to the cap. The other is a
/// reply whose envelope (group totals, facets) is itself over the cap: it is
/// never cut, and the page holds its one row. shortcut: spec 073 and 064 name
/// no reply size, so 512 KiB is the r6 review's figure; replace it when a spec
/// sets one.
pub const MAX_REPLY_BYTES: usize = 512 * 1024;

/// What one reply has used of its [`MAX_REPLY_BYTES`].
pub struct ReplyBudget {
    used: usize,
    rows: usize,
}

impl ReplyBudget {
    /// The budget of a reply that is `envelope`, serialized with no rows and a
    /// null `next`, plus its rows.
    pub fn new(envelope: &impl Serialize) -> Result<Self> {
        Ok(Self { used: json_len(envelope)?, rows: 0 })
    }

    /// Whether `row` fits, and takes it if so. `cursor` is the `next` the
    /// reply would carry if it ended at `row`, `None` when `row` is the last
    /// there is. The first row always fits.
    pub fn take(&mut self, row: &impl Serialize, cursor: Option<&str>) -> Result<bool> {
        let bytes = json_len(row)?.saturating_add(usize::from(self.rows > 0));
        // A cursor takes the place of the 4 bytes of `null`.
        let next = match cursor {
            Some(cursor) => json_len(&cursor)?.saturating_sub(4),
            None => 0,
        };
        let total = self.used.saturating_add(bytes).saturating_add(next);
        if self.rows > 0 && total > MAX_REPLY_BYTES {
            return Ok(false);
        }
        self.used = self.used.saturating_add(bytes);
        self.rows += 1;
        Ok(true)
    }
}

/// `value`'s size as JSON, the form the shell replies in.
fn json_len(value: &impl Serialize) -> Result<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}
