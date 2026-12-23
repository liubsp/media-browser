//! The `Range` header of RFC 9110, section 14, for a single range.

use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub enum Selected {
    Whole,
    Part(Range<u64>),
    /// The range lies past the end of the file.
    Nothing,
}

/// What a `Range` header selects of a file of `len` bytes. A header that is malformed, or asks for several ranges,
/// is ignored, as the RFC allows: the whole file is a valid answer to it.
pub fn select(header: &[u8], len: u64) -> Selected {
    parse(header, len).unwrap_or(Selected::Whole)
}

fn parse(header: &[u8], len: u64) -> Option<Selected> {
    let (unit, range) = std::str::from_utf8(header).ok()?.split_once('=')?;
    if !unit.trim().eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (first, last) = range.trim().split_once('-')?;
    let range = if first.is_empty() {
        len.saturating_sub(number(last)?)..len
    } else {
        let first = number(first)?;
        let last = if last.is_empty() {
            u64::MAX
        } else {
            number(last)?
        };
        if last < first {
            return None;
        }
        first..len.min(last.saturating_add(1))
    };
    Some(if range.is_empty() {
        Selected::Nothing
    } else {
        Selected::Part(range)
    })
}

/// A number too large for `u64` lies past the end of any file, as `u64::MAX` does.
fn number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().unwrap_or(u64::MAX))
}
