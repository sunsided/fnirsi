//! Large seven-segment style digits drawn with box characters.

/// Number of text rows a large digit takes.
pub const ROWS: usize = 3;

/// Returns the three rows of the glyph for `c`.
///
/// Digits, the minus sign and the blank are three cells wide; the decimal point is one.
/// Any other character renders as a blank.
const fn glyph(c: char) -> [&'static str; ROWS] {
    match c {
        '0' => ["┏━┓", "┃ ┃", "┗━┛"],
        '1' => ["  ╻", "  ┃", "  ╹"],
        '2' => ["╺━┓", "┏━┛", "┗━╸"],
        '3' => ["╺━┓", "╺━┫", "╺━┛"],
        '4' => ["╻ ╻", "┗━┫", "  ╹"],
        '5' => ["┏━╸", "┗━┓", "╺━┛"],
        '6' => ["┏━╸", "┣━┓", "┗━┛"],
        '7' => ["╺━┓", "  ┃", "  ╹"],
        '8' => ["┏━┓", "┣━┫", "┗━┛"],
        '9' => ["┏━┓", "┗━┫", "╺━┛"],
        '-' => ["   ", "╺━╸", "   "],
        '.' => [" ", " ", "▪"],
        _ => ["   ", "   ", "   "],
    }
}

/// Renders `text` in large digits, one string per row. Glyphs are one cell apart.
#[must_use]
pub fn render(text: &str) -> [String; ROWS] {
    let mut rows = [String::new(), String::new(), String::new()];

    for c in text.chars() {
        for (row, part) in rows.iter_mut().zip(glyph(c)) {
            row.push_str(part);
            row.push(' ');
        }
    }

    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All rows of a rendering have the same width, whatever the characters.
    #[test]
    fn rows_have_equal_width() {
        let rows = render(" 12.34-x");
        let width = rows[0].chars().count();

        assert_eq!(width, 7 * 4 + 2);
        assert!(rows.iter().all(|row| row.chars().count() == width));
    }

    /// Every digit and the minus sign has its own glyph, none of them blank.
    #[test]
    fn each_character_has_its_own_glyph() {
        let characters = "0123456789-";
        let blank = glyph(' ');

        for (index, c) in characters.char_indices() {
            assert_ne!(glyph(c), blank, "{c}");

            for other in characters[index + 1..].chars() {
                assert_ne!(glyph(c), glyph(other), "{c} and {other}");
            }
        }
    }
}
