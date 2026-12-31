//! Render a small, non-executable Markdown subset into measured terminal spans.
use super::*;

pub(in crate::tui) const TITLE: Color = Color::Rgb {
    r: 121,
    g: 226,
    b: 207,
};
pub(in crate::tui) const STRONG: Color = Color::Rgb {
    r: 246,
    g: 248,
    b: 255,
};
pub(in crate::tui) const EMPHASIS: Color = Color::Rgb {
    r: 168,
    g: 186,
    b: 211,
};
pub(in crate::tui) const CODE: Color = Color::Rgb {
    r: 237,
    g: 201,
    b: 143,
};

fn inline(mut s: &str, base: Color) -> Line {
    let mut spans = vec![];
    while let Some(i) = s.find(['*', '`']) {
        if i > 0 {
            spans.push((base, s[..i].into()));
        }
        s = &s[i..];
        let (mark, ink) = if s.starts_with("**") {
            ("**", STRONG)
        } else if s.starts_with('`') {
            ("`", CODE)
        } else {
            ("*", EMPHASIS)
        };
        s = &s[mark.len()..];
        if let Some(end) = s
            .find(mark)
            .filter(|n| *n > 0 && !s[..*n].starts_with(' ') && !s[..*n].ends_with(' '))
        {
            spans.push((ink, s[..end].into()));
            s = &s[end + mark.len()..];
        } else {
            spans.push((base, mark.into()));
        }
    }
    if !s.is_empty() {
        spans.push((base, s.into()));
    }
    spans
}

fn paragraph(out: &mut Vec<Line>, width: usize, prefix: &str, spans: Line) {
    let indent = prefix.width();
    let mut line = vec![(DIM, prefix.to_owned())];
    let mut used = indent;
    for (ink, text) in spans {
        // Keep a short highlighted phrase together if it fits on a fresh line.
        if ink != BASE
            && used > indent
            && text.width() <= width - indent
            && used + text.width() > width
        {
            out.push(line);
            line = vec![(DIM, " ".repeat(indent))];
            used = indent;
        }
        for g in text.graphemes(true) {
            let size = g.width();
            if used + size > width {
                out.push(line);
                line = vec![(DIM, " ".repeat(indent))];
                used = indent;
            }
            if let Some((color, last)) = line.last_mut()
                && *color == ink
            {
                last.push_str(g)
            } else {
                line.push((ink, g.into()));
            }
            used += size;
        }
    }
    out.push(line);
}

pub(super) fn render(out: &mut Vec<Line>, body: &str, w: usize) {
    let width = w.saturating_sub(2).clamp(12, 110);
    let mut fenced = false;
    for raw in body.lines() {
        let s = raw.trim();
        if s.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            paragraph(out, width, "    │ ", vec![(CODE, raw.into())]);
            continue;
        }
        if s.is_empty() {
            if out.last().is_some_and(|row| !row.is_empty()) {
                out.push(vec![])
            }
            continue;
        }
        if matches!(s, "---" | "***" | "___") {
            out.push(vec![(DIM, format!("    {}", "─".repeat(width - 6)))]);
            continue;
        }
        let heading = s.trim_start_matches('#');
        let number = s.split_once(". ").filter(|(n, _)| {
            !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())
        });
        let (prefix, text, color) = if heading.len() < s.len() && heading.starts_with(' ') {
            if out.last().is_some_and(|r| !r.is_empty()) {
                out.push(vec![])
            }
            ("    ".to_owned(), heading.trim_start(), TITLE)
        } else if let Some(body) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* ").or_else(|| s.strip_prefix("+ ")))
        {
            (
                if raw.starts_with("  ") {
                    "      ◦ "
                } else {
                    "    • "
                }
                .into(),
                body,
                BASE,
            )
        } else if let Some((n, body)) = number {
            (format!("    {n}. "), body, BASE)
        } else if let Some(body) = s.strip_prefix("> ") {
            ("    │ ".into(), body, EMPHASIS)
        } else {
            ("    ".into(), s, BASE)
        };
        paragraph(out, width, &prefix, inline(text, color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatted_chinese_wraps_and_unfinished_markers_are_literal() {
        let mut lines = vec![];
        render(
            &mut lines,
            "## 今日观察\n- **量价**与 *风险* 及 `MA20`📈\n> 观察\n```\n**原文**\n```\n**未完成",
            18,
        );
        assert!(
            lines
                .iter()
                .all(|l| l.iter().map(|(_, s)| s.width()).sum::<usize>() <= 16)
        );
        let spans: Line = lines.into_iter().flatten().collect();
        for (c, s) in [
            (TITLE, "今日观察"),
            (STRONG, "量价"),
            (EMPHASIS, "风险"),
            (CODE, "MA20"),
            (CODE, "**原文**"),
            (BASE, "**未完成"),
        ] {
            assert!(spans.contains(&(c, s.to_owned())), "{spans:?}");
        }
    }
}
