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

// A delta can stop inside a delimiter. Keep styles local to this line,
// and never interpret escaped stars, literal code, *ST names or arithmetic.
fn inline(mut s: &str, base: Color) -> Line {
    let mut spans = vec![];
    let mut bold = false;
    let mut italic = false;
    let mut prev = None;
    while !s.is_empty() {
        let ink = if bold {
            STRONG
        } else if italic {
            EMPHASIS
        } else {
            base
        };
        let n = s.find(['*', '`', '\\']).unwrap_or(s.len());
        if n > 0 {
            spans.push((ink, s[..n].into()));
            prev = s[..n].chars().next_back();
            s = &s[n..];
            continue;
        }
        if s.starts_with('\\') {
            let literal = if s[1..].starts_with(['*', '`', '\\']) {
                s = &s[1..];
                true
            } else {
                false
            };
            prev = s.chars().next();
            spans.push((ink, s[..1].into()));
            s = &s[1..];
            if literal {
                prev = None;
            }
            continue;
        }
        if let Some(rest) = s.strip_prefix('`') {
            let (code, tail) = rest.split_once('`').unwrap_or((rest, ""));
            spans.push((CODE, code.into()));
            s = tail;
            prev = None;
            continue;
        }
        let rest = s.trim_start_matches('*');
        let n = s.len() - rest.len();
        if n == 3 && rest.starts_with("ST") {
            bold = !bold;
            spans.push((STRONG, "*".into()));
            s = rest;
            prev = None;
            continue;
        }
        let next = rest.chars().next();
        let arithmetic = prev.is_some_and(|c: char| c.is_ascii_digit() || c == ')')
            && next.is_some_and(|c| c.is_ascii_digit() || c == '(');
        if n > 3
            || arithmetic
            || (n == 1
                && (rest.starts_with("ST")
                    || (!italic && next.is_some_and(char::is_whitespace))
                    || (prev.is_some_and(|c| c.is_ascii_alphabetic())
                        && next.is_some_and(|c| c.is_ascii_alphabetic()))))
        {
            spans.push((ink, s[..n].into()));
        } else {
            if n >= 2 {
                bold = !bold;
            }
            if n % 2 == 1 {
                italic = !italic;
            }
        }
        s = rest;
        prev = None;
    }
    spans
}

pub(super) fn plain(s: &str) -> String {
    inline(s.strip_prefix("* ").unwrap_or(s), BASE)
        .into_iter()
        .map(|(_, s)| s)
        .collect()
}

pub(super) fn work(out: &mut Vec<Line>, body: &str, w: usize) {
    for line in body.lines() {
        paragraph(
            out,
            w.saturating_sub(2).max(12),
            "  · ",
            inline(line.strip_prefix("* ").unwrap_or(line), EMPHASIS),
        );
    }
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
    fn streamed_stars_and_financial_literals() {
        for s in [
            "*",
            "**",
            "**持",
            "**持有*",
            "**持有**",
            "***重点***",
            "**关注 *风险* 区间**",
            "** 关注 **",
            "*观察*▍",
        ] {
            assert!(!plain(s).contains('*'), "{s}");
        }
        assert_eq!(
            plain(r"*ST示例 10*20 3 * 4 `**原文**` \*"),
            "*ST示例 10*20 3 * 4 **原文** *"
        );
        assert_eq!(plain("* ***ST示例**"), "*ST示例");
        assert_eq!(plain("**收盘价**与*量能*"), "收盘价与量能");
    }
    #[test]
    fn formatted_chinese_wraps_and_unfinished_markers_are_hidden() {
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
            (STRONG, "未完成"),
        ] {
            assert!(spans.contains(&(c, s.to_owned())), "{spans:?}");
        }
    }
}
