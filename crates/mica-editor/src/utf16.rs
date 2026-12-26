//! UTF-16 code-unit indexing utilities.
//!
//! `mica-core::MicaDoc` uses `OffsetKind::Utf16` and platform IMEs / Flutter
//! `TextPainter` address text in UTF-16 code units. Every offset in
//! `mica-editor` follows the same coordinate system, and every helper here
//! refuses to slice or park a boundary between the two halves of a UTF-16
//! surrogate pair (emoji, CJK Extension B, mathematical symbols outside BMP).

/// Length of `s` in UTF-16 code units.
#[inline]
pub fn utf16_len(s: &str) -> u32 {
  s.encode_utf16().count() as u32
}

/// Convert a UTF-16 offset into a UTF-8 byte index in `s`.
///
/// If `u16_off` lands strictly inside a 2-unit surrogate pair:
/// - `round_up == false` snaps back to the start of that scalar value;
/// - `round_up == true` snaps forward to the end of that scalar value.
pub fn utf16_to_byte(s: &str, u16_off: u32, round_up: bool) -> usize {
  let mut units = 0u32;
  for (byte_idx, ch) in s.char_indices() {
    if units == u16_off {
      return byte_idx;
    }
    let next = units + ch.len_utf16() as u32;
    if next > u16_off {
      return if round_up {
        byte_idx + ch.len_utf8()
      } else {
        byte_idx
      };
    }
    units = next;
  }
  s.len()
}

/// Snap a UTF-16 offset to a valid scalar-value boundary inside `s`.
///
/// Never lands between a high and low surrogate. Clamps to `[0, utf16_len(s)]`.
pub fn snap_utf16_boundary(s: &str, u16_off: u32, forward: bool) -> u32 {
  let mut units = 0u32;
  for ch in s.chars() {
    if units == u16_off {
      return units;
    }
    let next = units + ch.len_utf16() as u32;
    if next > u16_off {
      return if forward { next } else { units };
    }
    units = next;
  }
  units
}

/// Previous scalar-value boundary strictly before `offset` (in UTF-16 units).
/// Returns `0` when `offset == 0`.
pub fn utf16_prev_boundary(s: &str, offset: u32) -> u32 {
  let target = snap_utf16_boundary(s, offset, false);
  if target == 0 {
    return 0;
  }
  let mut prev = 0u32;
  let mut units = 0u32;
  for ch in s.chars() {
    if units >= target {
      break;
    }
    prev = units;
    units += ch.len_utf16() as u32;
  }
  prev
}

/// Next scalar-value boundary strictly after `offset` (in UTF-16 units).
/// Returns `utf16_len(s)` when at or past the end.
pub fn utf16_next_boundary(s: &str, offset: u32) -> u32 {
  let target = snap_utf16_boundary(s, offset, true);
  let mut units = 0u32;
  for ch in s.chars() {
    let next = units + ch.len_utf16() as u32;
    if units == target {
      return next;
    }
    units = next;
  }
  units
}

/// Slice `s` by UTF-16 `[start, end)`, clamping and snapping off surrogate halves.
pub fn utf16_slice(s: &str, start: u32, end: u32) -> &str {
  let end = end.max(start);
  let mut units = 0u32;
  let mut lo: Option<usize> = None;
  let mut hi: Option<usize> = None;
  for (byte_idx, ch) in s.char_indices() {
    let next = units + ch.len_utf16() as u32;
    if lo.is_none() && (units == start || next > start) {
      lo = Some(byte_idx);
    }
    if hi.is_none() {
      if units == end {
        hi = Some(byte_idx);
        break;
      }
      if next > end {
        hi = Some(byte_idx + ch.len_utf8());
        break;
      }
    }
    units = next;
  }
  let lo = lo.unwrap_or(s.len());
  let hi = hi.unwrap_or(s.len()).max(lo);
  &s[lo..hi]
}

/// Split `s` at UTF-16 offset `at`. Snaps forward if `at` lands mid-surrogate.
pub fn utf16_split_at(s: &str, at: u32) -> (&str, &str) {
  let byte_idx = utf16_to_byte(s, at, true);
  s.split_at(byte_idx)
}

/// Replace UTF-16 range `[start, end)` in `s` with `replacement`.
/// Returns `(new_string, actual_start_u16, actual_end_u16)` where start/end are
/// snapped off surrogate pairs.
pub fn utf16_replace_range(s: &str, start: u32, end: u32, replacement: &str) -> (String, u32, u32) {
  let mut units = 0u32;
  let mut lo: Option<(usize, u32)> = None;
  let mut hi: Option<(usize, u32)> = None;
  let mut eff_end = end;
  for (byte_idx, ch) in s.char_indices() {
    let next = units + ch.len_utf16() as u32;
    if lo.is_none() && (units == start || next > start) {
      lo = Some((byte_idx, units));
      eff_end = end.max(units);
    }
    if lo.is_some() && hi.is_none() {
      if units == eff_end {
        hi = Some((byte_idx, units));
        break;
      }
      if next > eff_end {
        hi = Some((byte_idx + ch.len_utf8(), next));
        break;
      }
    }
    units = next;
  }
  let (lo_byte, s_u16) = lo.unwrap_or((s.len(), units));
  let (hi_byte, e_u16) = hi.unwrap_or((s.len(), units));
  let mut out = String::with_capacity(lo_byte + replacement.len() + (s.len() - hi_byte));
  out.push_str(&s[..lo_byte]);
  out.push_str(replacement);
  out.push_str(&s[hi_byte..]);
  (out, s_u16, e_u16)
}

#[inline]
pub fn is_low_surrogate(u: u16) -> bool {
  (0xDC00..=0xDFFF).contains(&u)
}

/// Length of the longest common prefix of `a` and `b` in UTF-16 code units,
/// never splitting a surrogate pair (zero heap allocations).
pub fn common_prefix_utf16(a: &str, b: &str) -> u32 {
  let mut prefix = 0u32;
  for (ca, cb) in a.chars().zip(b.chars()) {
    if ca != cb {
      break;
    }
    prefix += ca.len_utf16() as u32;
  }
  prefix
}

/// Length of the longest common suffix of `a` and `b` in UTF-16 code units
/// starting at or after `prefix` (never overlapping `prefix`, never splitting a
/// surrogate pair, zero heap allocations).
pub fn common_suffix_utf16(a: &str, b: &str, prefix: u32) -> u32 {
  let a_start = utf16_to_byte(a, prefix, true);
  let b_start = utf16_to_byte(b, prefix, true);
  let mut suffix = 0u32;
  for (ca, cb) in a[a_start..].chars().rev().zip(b[b_start..].chars().rev()) {
    if ca != cb {
      break;
    }
    suffix += ca.len_utf16() as u32;
  }
  suffix
}

/// Compute the replaced range `(prefix, old_end)` in `old_text` for an edit to
/// `new_text`, biased toward the pre-edit selection `[prev_start, prev_end]`
/// when repeated characters make the raw prefix/suffix diff ambiguous
/// (mirrors `text_common.dart::diffEditRange`, gh#192).
pub fn diff_edit_range(
  old_text: &str,
  new_text: &str,
  prev_start: Option<u32>,
  prev_end: Option<u32>,
  next_caret: Option<u32>,
) -> (u32, u32) {
  let old_len = utf16_len(old_text);
  let new_len = utf16_len(new_text);
  let mut prefix = common_prefix_utf16(old_text, new_text);
  let mut old_end = old_len - common_suffix_utf16(old_text, new_text, prefix);

  if let (Some(ps), Some(pe)) = (prev_start, prev_end) {
    let s = snap_utf16_boundary(old_text, ps.min(old_len), false);
    let e = snap_utf16_boundary(old_text, pe.clamp(s, old_len), true);
    if s != e {
      if prefix > s {
        prefix = s;
      }
      if old_end < e {
        old_end = e;
      }
    } else {
      let delta = new_len as i64 - old_len as i64;
      if delta > 0
        && old_end == prefix
        && prefix > s
        && next_caret.is_none_or(|nc| nc as i64 == s as i64 + delta)
        && utf16_slice(old_text, s, old_len)
          == utf16_slice(new_text, (s as i64 + delta) as u32, new_len)
      {
        prefix = s;
        old_end = s;
      } else if delta < 0
        && let Some(nc) = next_caret
        && nc as i64 == s as i64 + delta
        && prefix > nc
        && utf16_slice(old_text, 0, nc) == utf16_slice(new_text, 0, nc)
        && utf16_slice(old_text, s, old_len) == utf16_slice(new_text, nc, new_len)
      {
        prefix = nc;
        old_end = s;
      }
    }
  }
  (prefix, old_end)
}

/// Extract the inserted text turning `old` into `next` (mirrors
/// `prose_input.dart::insertedText`).
pub fn inserted_text_utf16(
  old: &str,
  next: &str,
  sel_start: Option<u32>,
  sel_end: Option<u32>,
) -> String {
  let old_len = utf16_len(old);
  let next_len = utf16_len(next);
  if let (Some(s0), Some(e0)) = (sel_start, sel_end)
    && s0 < e0
  {
    let start = snap_utf16_boundary(old, s0.min(old_len), false);
    let end = snap_utf16_boundary(old, e0.clamp(start, old_len), true);
    let tail = old_len - end;
    if next_len >= start + tail
      && utf16_slice(next, 0, start) == utf16_slice(old, 0, start)
      && utf16_slice(next, next_len - tail, next_len) == utf16_slice(old, end, old_len)
    {
      return utf16_slice(next, start, next_len - tail).to_string();
    }
  }
  let prefix = common_prefix_utf16(old, next);
  let suffix = common_suffix_utf16(old, next, prefix);
  utf16_slice(next, prefix, next_len - suffix).to_string()
}

/// Find the UTF-16 offset of the first occurrence of ASCII char `needle` in `s`
/// at or after `from_u16`, or `None`.
pub fn utf16_find_char_from(s: &str, needle: char, from_u16: u32) -> Option<u32> {
  let mut units = 0u32;
  for ch in s.chars() {
    if units >= from_u16 && ch == needle {
      return Some(units);
    }
    units += ch.len_utf16() as u32;
  }
  None
}

/// Find the UTF-16 offset of the last occurrence of `needle` in `s` strictly
/// before or at `before_u16` (inclusive), or `None`.
pub fn utf16_rfind_char_before(s: &str, needle: char, max_u16: u32) -> Option<u32> {
  let mut found = None;
  let mut units = 0u32;
  for ch in s.chars() {
    if units > max_u16 {
      break;
    }
    if ch == needle {
      found = Some(units);
    }
    units += ch.len_utf16() as u32;
  }
  found
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn single_pass_slice_and_replace_match_surrogate_and_cjk_semantics() {
    let s = "a😀你b"; // u16 offsets: a[0..1), 😀[1..3), 你[3..4), b[4..5)
    assert_eq!(utf16_slice(s, 0, 0), "");
    assert_eq!(utf16_slice(s, 1, 3), "😀");
    assert_eq!(utf16_slice(s, 2, 2), "😀");
    assert_eq!(utf16_slice(s, 2, 1), "😀");
    assert_eq!(utf16_slice(s, 1, 2), "😀");
    assert_eq!(utf16_slice(s, 2, 3), "😀");
    assert_eq!(utf16_slice(s, 3, 5), "你b");
    assert_eq!(utf16_slice(s, 5, 99), "");

    assert_eq!(utf16_replace_range(s, 2, 2, "X"), ("aX你b".into(), 1, 3));
    assert_eq!(utf16_replace_range(s, 2, 1, "X"), ("aX😀你b".into(), 1, 1));
    assert_eq!(utf16_replace_range(s, 1, 4, "Z"), ("aZb".into(), 1, 4));
    assert_eq!(utf16_replace_range(s, 9, 12, "!"), ("a😀你b!".into(), 5, 5));
  }

  #[test]
  fn common_prefix_and_suffix_preserve_surrogate_pairs() {
    // 😀 (D83D DE00) vs 😁 (D83D DE01) share high surrogate: prefix must be 0.
    assert_eq!(common_prefix_utf16("😀", "😁"), 0);
    assert_eq!(common_prefix_utf16("a😀x", "a😁x"), 1);
    assert_eq!(common_prefix_utf16("你好😀a", "你好😀b"), 4);

    // Same low surrogate (U+1F600 vs U+1FA00): suffix must not split pair.
    assert_eq!(common_suffix_utf16("\u{1F600}", "\u{1FA00}", 0), 0);
    assert_eq!(common_suffix_utf16("x😀", "y😀", 0), 2);
    assert_eq!(common_suffix_utf16("😀x", "😀x", 1), 1);
    assert_eq!(common_suffix_utf16("😀😀", "😀", 2), 0);
  }
}
