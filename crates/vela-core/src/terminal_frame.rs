use serde::Serialize;

/// Versioned complete viewport; no device escape sequences or links.
#[derive(Serialize)]
pub struct TerminalFrame {
    version: u8,
    rows: Vec<Vec<Span>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct Style {
    #[serde(skip_serializing_if = "Option::is_none")]
    fg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bg: Option<Color>,
    #[serde(skip_serializing_if = "is_false")]
    bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    underline: bool,
    #[serde(skip_serializing_if = "is_false")]
    inverse: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum Color {
    Index(u8),
    Rgb([u8; 3]),
}

#[derive(Serialize)]
struct Span {
    text: String,
    #[serde(flatten)]
    style: Style,
}

#[cfg(any(windows, test))]
impl TerminalFrame {
    pub(crate) fn from_screen(screen: &vt100::Screen) -> Option<Self> {
        // Refuse oversized frames; the original plain snapshot remains available.
        const MAX_CELLS: usize = 20_000;
        let (height, width) = screen.size();
        let (height, width) = (height.get(), width.get());
        if usize::from(height) * usize::from(width) > MAX_CELLS {
            return None;
        }
        let mut rows = Vec::with_capacity(height.into());
        for row in 0..height {
            let mut spans: Vec<Span> = Vec::new();
            for col in 0..width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let style = Style {
                    fg: color(cell.fgcolor()),
                    bg: color(cell.bgcolor()),
                    bold: cell.bold(),
                    underline: cell.underline(),
                    inverse: cell.inverse(),
                };
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                if let Some(last) = spans.last_mut().filter(|span| span.style == style) {
                    last.text.extend(text.chars().filter(|ch| !ch.is_control()));
                } else {
                    spans.push(Span {
                        text: text.chars().filter(|ch| !ch.is_control()).collect(),
                        style,
                    });
                }
            }
            // Unstyled trailing blanks needn't inflate the viewport. Styled
            // blanks (e.g. a color fill) must be kept.
            if let Some(last) = spans
                .last_mut()
                .filter(|span| span.style == Style::default())
            {
                last.text.truncate(last.text.trim_end_matches(' ').len());
                if last.text.is_empty() {
                    spans.pop();
                }
            }
            rows.push(spans);
        }
        while rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        Some(Self { version: 1, rows })
    }
}

#[cfg(any(windows, test))]
fn color(value: vt100::Color) -> Option<Color> {
    match value {
        vt100::Color::Default => None,
        vt100::Color::Idx(value) => Some(Color::Index(value)),
        vt100::Color::Rgb(red, green, blue) => Some(Color::Rgb([red, green, blue])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::num::NonZeroU16;

    #[test]
    fn snapshots_real_vt_cells_and_never_replays_escape_sequences() {
        let mut parser =
            vt100::Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(24).unwrap(), 0);
        parser.process(b"\x1b]8;;https://example.invalid\x07\x1b[31;1mred\x1b[0m");
        parser.process("\x1b[48;2;1;2;3;4;7m中  \x1b[0m\r\nplain".as_bytes());
        let frame = TerminalFrame::from_screen(parser.screen()).unwrap();
        assert_eq!(
            serde_json::to_value(&frame).unwrap(),
            json!({"version":1,"rows":[
                [{"text":"red","fg":1,"bold":true},
                 {"text":"中  ","bg":[1,2,3],"underline":true,"inverse":true}],
                [{"text":"plain"}]
            ]})
        );
    }

    #[test]
    fn oversized_screen_refuses_styled_frame_without_losing_plain_snapshot() {
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(201).unwrap(),
            NonZeroU16::new(100).unwrap(),
            0,
        );
        parser.process(b"fallback");
        assert!(TerminalFrame::from_screen(parser.screen()).is_none());
        assert_eq!(parser.screen().contents(), "fallback");
    }
}
