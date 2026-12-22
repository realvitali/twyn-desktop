//! The chat message box: editing the draft and wrapping it to the box.
use crossterm::event::KeyCode as K;
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

/// The longest message, in bytes.
const MAX: usize = 4000;

/// Where the cursor is, given how many bytes of the draft come after it.
pub fn cursor(draft: &str, after: usize) -> usize {
    draft.floor_char_boundary(draft.len().saturating_sub(after))
}

/// A key press in the message box.
pub fn edit(draft: &mut String, after: &mut usize, key: K) {
    let mut at = cursor(draft, *after);
    let left = draft[..at].chars().next_back().map_or(0, char::len_utf8);
    let right = draft[at..].chars().next().map_or(0, char::len_utf8);
    match key {
        K::Left => at -= left,
        K::Right => at += right,
        K::Home => at = draft[..at].rfind('\n').map_or(0, |i| i + 1),
        K::End => at = draft[at..].find('\n').map_or(draft.len(), |i| at + i),
        K::Backspace if left > 0 => {
            at -= left;
            draft.remove(at);
        }
        K::Delete if right > 0 => {
            draft.remove(at);
        }
        K::Char(c) if !c.is_control() && draft.len() + c.len_utf8() <= MAX => {
            draft.insert(at, c);
            at += c.len_utf8();
        }
        _ => {}
    }
    *after = draft.len() - at;
}

/// Pasted text as it can be typed: terminals send its line breaks as carriage returns.
pub fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

/// Put text in at the cursor. False when its end didn't fit.
pub fn insert(draft: &mut String, after: &mut usize, text: &str) -> bool {
    let at = cursor(draft, *after);
    let end = text.floor_char_boundary(MAX.saturating_sub(draft.len()));
    draft.insert_str(at, &text[..end]);
    *after = draft.len() - at - end;
    end == text.len()
}

/// The lines `text` takes at this width, broken at spaces where it can be.
pub fn wrap(text: &str, width: usize) -> Vec<Range<usize>> {
    let (mut lines, mut start, mut space, mut used) = (vec![], 0, None, 0);
    for (i, c) in text.char_indices() {
        if c == '\n' {
            lines.push(start..i);
            (start, space, used) = (i + 1, None, 0);
            continue;
        }
        let w = c.width().unwrap_or(0);
        if c == ' ' {
            space = Some(i + 1);
        } else if used + w > width && i > start {
            let end = space.take().unwrap_or(i);
            lines.push(start..end);
            start = end;
            used = unicode_width::UnicodeWidthStr::width(&text[start..i]);
        }
        used += w;
    }
    lines.push(start..text.len());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_moves_through_a_draft() {
        let (mut draft, mut after) = ("helo wörld".to_string(), 0);
        for _ in 0..7 {
            edit(&mut draft, &mut after, K::Left);
        }
        edit(&mut draft, &mut after, K::Char('l'));
        assert_eq!(draft, "hello wörld");
        edit(&mut draft, &mut after, K::Home);
        edit(&mut draft, &mut after, K::Delete);
        edit(&mut draft, &mut after, K::Char('H'));
        edit(&mut draft, &mut after, K::End);
        edit(&mut draft, &mut after, K::Backspace);
        assert_eq!((draft.as_str(), after), ("Hello wörl", 0));
        // A draft that was cleared or swapped can be shorter than where the cursor was.
        assert_eq!(cursor("ö", 1), 0);
        assert_eq!(cursor("", 9), 0);
    }

    #[test]
    fn a_paste_stays_one_message() {
        let (mut draft, mut after) = ("see:  ok?".to_string(), 4);
        let pasted = clean("one\r\ntwo\r\tthree\u{1b}");
        assert!(insert(&mut draft, &mut after, &pasted));
        assert_eq!(draft, "see: one\ntwo\n    three ok?");
        assert_eq!(&draft[cursor(&draft, after)..], " ok?");
        assert!(!insert(&mut draft, &mut after, &"é".repeat(MAX)));
        assert!(draft.len() >= MAX - 1 && draft.ends_with(" ok?"));
    }

    #[test]
    fn long_messages_wrap() {
        let lines = |text| -> Vec<&str> { wrap(text, 8).into_iter().map(|l| &text[l]).collect() };
        assert_eq!(lines("one two three"), ["one two ", "three"]);
        assert_eq!(lines("abcdefghij k"), ["abcdefgh", "ij k"]);
        assert_eq!(lines("one\n\ntwo\n"), ["one", "", "two", ""]);
        assert_eq!(lines(""), [""]);
    }
}
