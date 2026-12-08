//! Lightweight pure-Rust Markdown parser and block-memoized Dioxus RSX renderer
//! for AI Assistant messages.

use dioxus_native::prelude::*;

/// Parsed block-level Markdown AST node implementing `PartialEq` for Dioxus block-level memoization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MdBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    BulletList(Vec<String>),
    OrderedList(Vec<String>),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
}

/// Parsed inline Markdown span inside headings, paragraphs, list items, and table cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MdSpan {
    Text(String),
    Bold(String),
    Code(String),
    Italic(String),
}

/// Renders Markdown prose into block-memoized Dioxus RSX elements (headings, weighted spans,
/// inline code, bullet/numbered lists, `tabular-nums` tables, and fenced code blocks).
pub fn render_markdown_blocks(text: &str) -> Element {
    let blocks = parse_markdown_blocks(text);
    rsx! {
        div { class: "md-root",
            for (idx, block) in blocks.into_iter().enumerate() {
                MarkdownBlockView { key: "mdb-{idx}", block }
            }
        }
    }
}

/// Memoized single-block Markdown component: completed blocks skip re-rendering during
/// live token streaming while only the trailing block updates.
#[component]
fn MarkdownBlockView(block: MdBlock) -> Element {
    match block {
        MdBlock::Heading { level, text } => {
            let cls = match level {
                1 => "md-h1",
                2 => "md-h2",
                _ => "md-h3",
            };
            rsx! {
                div { class: "{cls}",
                    {render_inline(&text)}
                }
            }
        }
        MdBlock::Paragraph(text) => rsx! {
            div { class: "md-p",
                {render_inline(&text)}
            }
        },
        MdBlock::BulletList(items) => rsx! {
            ul { class: "md-list",
                for (i_idx, item) in items.into_iter().enumerate() {
                    li { key: "mdli-{i_idx}", class: "md-list-item",
                        {render_inline(&item)}
                    }
                }
            }
        },
        MdBlock::OrderedList(items) => rsx! {
            ol { class: "md-list ordered",
                for (i_idx, item) in items.into_iter().enumerate() {
                    li { key: "mdol-{i_idx}", class: "md-list-item tabular-nums",
                        {render_inline(&item)}
                    }
                }
            }
        },
        MdBlock::Table { headers, rows } => rsx! {
            div { class: "md-table-wrap",
                table { class: "md-table tabular-nums",
                    thead {
                        tr {
                            for (h_idx, head) in headers.into_iter().enumerate() {
                                th { key: "mdth-{h_idx}",
                                    {render_inline(&head)}
                                }
                            }
                        }
                    }
                    tbody {
                        for (r_idx, row) in rows.into_iter().enumerate() {
                            tr { key: "mdtr-{r_idx}",
                                for (c_idx, cell) in row.into_iter().enumerate() {
                                    td { key: "mdtd-{r_idx}-{c_idx}", class: "tabular-nums",
                                        {render_inline(&cell)}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
        MdBlock::CodeBlock { lang, code } => rsx! {
            div { class: "md-code-block",
                if !lang.is_empty() {
                    div { class: "md-code-lang mono", "{lang}" }
                }
                pre { class: "md-code-pre mono", "{code}" }
            }
        },
    }
}

fn render_inline(text: &str) -> Element {
    let spans = parse_inline_spans(text);
    rsx! {
        for (idx, span) in spans.into_iter().enumerate() {
            match span {
                MdSpan::Text(s) => rsx! { span { key: "mds-{idx}", "{s}" } },
                MdSpan::Bold(s) => rsx! { span { key: "mds-{idx}", class: "md-bold", "{s}" } },
                MdSpan::Code(s) => rsx! { code { key: "mds-{idx}", class: "md-inline-code mono", "{s}" } },
                MdSpan::Italic(s) => rsx! { em { key: "mds-{idx}", class: "md-italic", "{s}" } },
            }
        }
    }
}

pub(crate) fn parse_markdown_blocks(input: &str) -> Vec<MdBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while let Some(&raw_line) = lines.get(i) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_owned();
            i += 1;
            let mut code_lines = Vec::new();
            while let Some(&code_line) = lines.get(i)
                && !code_line.trim().starts_with("```")
            {
                code_lines.push(code_line);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        if let Some((level, heading_text)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                text: heading_text.to_owned(),
            });
            i += 1;
            continue;
        }

        if is_table_start(&lines, i) {
            let headers = split_table_row(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while let Some(&row_line) = lines.get(i) {
                let row_trimmed = row_line.trim();
                if row_trimmed.is_empty() || !row_trimmed.contains('|') {
                    break;
                }
                rows.push(split_table_row(row_trimmed));
                i += 1;
            }
            blocks.push(MdBlock::Table { headers, rows });
            continue;
        }

        if parse_bullet_item(trimmed).is_some() {
            let items = collect_list_items(&lines, &mut i, parse_bullet_item);
            blocks.push(MdBlock::BulletList(items));
            continue;
        }

        if parse_ordered_item(trimmed).is_some() {
            let items = collect_list_items(&lines, &mut i, parse_ordered_item);
            blocks.push(MdBlock::OrderedList(items));
            continue;
        }

        let mut para = Vec::new();
        while let Some(&line) = lines.get(i) {
            let cur = line.trim();
            if cur.is_empty()
                || cur.starts_with("```")
                || parse_heading(cur).is_some()
                || parse_bullet_item(cur).is_some()
                || parse_ordered_item(cur).is_some()
                || is_table_start(&lines, i)
            {
                break;
            }
            para.push(cur);
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(MdBlock::Paragraph(para.join(" ")));
        }
    }

    blocks
}

fn is_table_start(lines: &[&str], idx: usize) -> bool {
    lines.get(idx).is_some_and(|line| line.trim().contains('|'))
        && lines
            .get(idx + 1)
            .is_some_and(|next| is_table_separator(next.trim()))
}

fn collect_list_items(
    lines: &[&str],
    idx: &mut usize,
    parse_item: fn(&str) -> Option<&str>,
) -> Vec<String> {
    let mut items = Vec::new();
    while let Some(&line) = lines.get(*idx) {
        if let Some(item) = parse_item(line.trim()) {
            items.push(item.to_owned());
            *idx += 1;
        } else {
            break;
        }
    }
    items
}

fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=4).contains(&hashes)
        && let Some(rest) = line.get(hashes..)
        && let Some(stripped) = rest.strip_prefix(' ')
    {
        return Some((hashes as u8, stripped.trim()));
    }
    None
}

fn parse_bullet_item(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .map(str::trim)
}

fn parse_ordered_item(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line.get(digits..)
        && let Some(after) = rest.strip_prefix(". ")
    {
        return Some(after.trim());
    }
    None
}

fn is_table_separator(line: &str) -> bool {
    if !line.contains('|') || !line.contains('-') {
        return false;
    }
    line.chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

fn flush_text_buf(buf: &mut String, spans: &mut Vec<MdSpan>) {
    if !buf.is_empty() {
        spans.push(MdSpan::Text(std::mem::take(buf)));
    }
}

pub(crate) fn parse_inline_spans(input: &str) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while let Some(&byte) = bytes.get(i) {
        if byte == b'`'
            && let Some(after) = input.get(i + 1..)
            && let Some((code, _)) = after.split_once('`')
        {
            flush_text_buf(&mut buf, &mut spans);
            spans.push(MdSpan::Code(code.to_owned()));
            i += code.len() + 2;
            continue;
        }

        if byte == b'*'
            && bytes.get(i + 1) == Some(&b'*')
            && let Some(after) = input.get(i + 2..)
            && let Some((bold, _)) = after.split_once("**")
            && !bold.is_empty()
        {
            flush_text_buf(&mut buf, &mut spans);
            spans.push(MdSpan::Bold(bold.to_owned()));
            i += bold.len() + 4;
            continue;
        }

        if byte == b'*'
            && let Some(after) = input.get(i + 1..)
            && let Some((italic, _)) = after.split_once('*')
            && !italic.is_empty()
        {
            flush_text_buf(&mut buf, &mut spans);
            spans.push(MdSpan::Italic(italic.to_owned()));
            i += italic.len() + 2;
            continue;
        }

        if let Some(ch) = input.get(i..).and_then(|s| s.chars().next()) {
            buf.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    flush_text_buf(&mut buf, &mut spans);
    spans
}

#[cfg(test)]
mod tests {
    use dioxus_native::prelude::*;

    use super::{
        MdBlock, MdSpan, parse_inline_spans, parse_markdown_blocks, render_markdown_blocks,
    };

    #[test]
    fn parses_headings_lists_tables_and_code_blocks() {
        let md = "\
### Level 02 Transfer Wall Check

Audited **36 columns** and `Column C-204` under EC2.

| Member | Utilization | Delta |
| --- | --- | --- |
| C-204 | `0.68` | +MYR 2,950.00 |
| B-201 | **0.81** | 0.00 |

- First check
- Second check

1. Review diff
2. Commit accepted

```json
{\"rev\": 2}
```";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks.len(), 6);
        assert_eq!(
            blocks[0],
            MdBlock::Heading {
                level: 3,
                text: "Level 02 Transfer Wall Check".to_owned(),
            }
        );
        assert_eq!(
            blocks[1],
            MdBlock::Paragraph("Audited **36 columns** and `Column C-204` under EC2.".to_owned())
        );
        assert_eq!(
            blocks[2],
            MdBlock::Table {
                headers: vec![
                    "Member".to_owned(),
                    "Utilization".to_owned(),
                    "Delta".to_owned(),
                ],
                rows: vec![
                    vec![
                        "C-204".to_owned(),
                        "`0.68`".to_owned(),
                        "+MYR 2,950.00".to_owned(),
                    ],
                    vec!["B-201".to_owned(), "**0.81**".to_owned(), "0.00".to_owned(),],
                ],
            }
        );
        assert_eq!(
            blocks[3],
            MdBlock::BulletList(vec!["First check".to_owned(), "Second check".to_owned()])
        );
        assert_eq!(
            blocks[4],
            MdBlock::OrderedList(vec!["Review diff".to_owned(), "Commit accepted".to_owned()])
        );
        assert_eq!(
            blocks[5],
            MdBlock::CodeBlock {
                lang: "json".to_owned(),
                code: "{\"rev\": 2}".to_owned(),
            }
        );
    }

    #[test]
    fn parses_inline_bold_code_italic_and_unclosed_markers_safely() {
        let spans = parse_inline_spans("Check **C-204** via `aec.audit_model` and *verify* 100%.");
        assert_eq!(
            spans,
            vec![
                MdSpan::Text("Check ".to_owned()),
                MdSpan::Bold("C-204".to_owned()),
                MdSpan::Text(" via ".to_owned()),
                MdSpan::Code("aec.audit_model".to_owned()),
                MdSpan::Text(" and ".to_owned()),
                MdSpan::Italic("verify".to_owned()),
                MdSpan::Text(" 100%.".to_owned()),
            ]
        );

        let unclosed = parse_inline_spans("Unclosed `code and **bold with × unit");
        assert_eq!(
            unclosed,
            vec![MdSpan::Text(
                "Unclosed `code and **bold with × unit".to_owned()
            )]
        );
    }

    #[component]
    fn MarkdownHarness() -> Element {
        render_markdown_blocks(
            "## Summary\n\n- Check `C-204`\n\n| A | B |\n| --- | --- |\n| 1 | 2 |",
        )
    }

    #[test]
    fn block_memoized_markdown_renders_cleanly_in_vdom() {
        let mut dom = VirtualDom::new(MarkdownHarness);
        dom.rebuild_in_place();
    }
}
