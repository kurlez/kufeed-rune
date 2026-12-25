//! HTML reader bodies → structured blocks and native Rune elements.
//! Real 每日推荐 reader tabs are HTML, not Markdown. This walker keeps every
//! heading, paragraph, list, table, quote, code block, and image key.

use scraper::{ElementRef, Html, Node};

#[derive(Clone, Debug, PartialEq)]
pub enum HtmlBlock {
    Heading {
        level: u8,
        id: String,
        text: String,
    },
    Paragraph {
        text: String,
        links: Vec<(String, String)>,
    },
    List {
        ordered: bool,
        items: Vec<String>,
    },
    Quote {
        text: String,
    },
    Code {
        lang: String,
        text: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Meta {
        rows: Vec<(String, String)>,
    },
    Image {
        key: String,
        src: String,
        alt: String,
    },
    Rule,
    Callout {
        title: String,
        text: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct HtmlDoc {
    pub blocks: Vec<HtmlBlock>,
}

impl HtmlDoc {
    pub fn visible_text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            match block {
                HtmlBlock::Heading { text, .. }
                | HtmlBlock::Paragraph { text, .. }
                | HtmlBlock::Quote { text }
                | HtmlBlock::Code { text, .. } => push_line(&mut out, text),
                HtmlBlock::List { items, .. } => {
                    for item in items {
                        push_line(&mut out, item);
                    }
                }
                HtmlBlock::Table { headers, rows } => {
                    push_line(&mut out, &headers.join(" "));
                    for row in rows {
                        push_line(&mut out, &row.join(" "));
                    }
                }
                HtmlBlock::Meta { rows } => {
                    for (k, v) in rows {
                        push_line(&mut out, &format!("{k} {v}"));
                    }
                }
                HtmlBlock::Image { alt, .. } => push_line(&mut out, alt),
                HtmlBlock::Callout { title, text } => {
                    push_line(&mut out, title);
                    push_line(&mut out, text);
                }
                HtmlBlock::Rule => {}
            }
        }
        out
    }

    pub fn headings_and_paragraphs(&self) -> Vec<String> {
        let mut out = Vec::new();
        for block in &self.blocks {
            match block {
                HtmlBlock::Heading { text, .. } | HtmlBlock::Paragraph { text, .. } => {
                    let t = collapse(text);
                    if !t.is_empty() {
                        out.push(t);
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn image_keys(&self) -> Vec<String> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                HtmlBlock::Image { key, src, .. } => {
                    if !key.is_empty() {
                        Some(key.clone())
                    } else if !src.is_empty() {
                        Some(src.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect()
    }
}

fn push_line(out: &mut String, text: &str) {
    let t = collapse(text);
    if t.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&t);
}

pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn looks_like_html(body: &str) -> bool {
    let t = body.trim_start();
    t.starts_with('<') && t.contains('>')
}

pub fn parse_html_cached(key: &str, html: &str) -> HtmlDoc {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<(VecDeque<String>, HashMap<String, HtmlDoc>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((VecDeque::new(), HashMap::new())));
    if let Ok(guard) = cache.lock() {
        if let Some(doc) = guard.1.get(key) {
            return doc.clone();
        }
    }
    let doc = parse_html(html);
    if let Ok(mut guard) = cache.lock() {
        if !guard.1.contains_key(key) {
            guard.0.push_back(key.to_string());
            guard.1.insert(key.to_string(), doc.clone());
            while guard.0.len() > 32 {
                if let Some(old) = guard.0.pop_front() {
                    guard.1.remove(&old);
                }
            }
        }
    }
    doc
}

pub fn parse_html(html: &str) -> HtmlDoc {
    let wrapped = if html.to_lowercase().contains("<html") {
        html.to_string()
    } else {
        format!("<div id=\"df-root\">{html}</div>")
    };
    let doc = Html::parse_fragment(&wrapped);
    let mut blocks = Vec::new();
    if let Some(root) = doc
        .select(&scraper::Selector::parse("#df-root").unwrap())
        .next()
    {
        walk_children(root, &mut blocks);
    } else {
        walk_children(doc.root_element(), &mut blocks);
    }
    HtmlDoc { blocks }
}

fn walk_children(el: ElementRef<'_>, out: &mut Vec<HtmlBlock>) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                let text = collapse(t);
                if !text.is_empty() {
                    out.push(HtmlBlock::Paragraph {
                        text,
                        links: Vec::new(),
                    });
                }
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    walk_element(child_el, out);
                }
            }
            _ => {}
        }
    }
}

fn walk_element(el: ElementRef<'_>, out: &mut Vec<HtmlBlock>) {
    let name = el.value().name();
    let class = el.value().attr("class").unwrap_or("");
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = name.as_bytes()[1] - b'0';
            out.push(HtmlBlock::Heading {
                level,
                id: el.value().attr("id").unwrap_or("").to_string(),
                text: collapse(&el.text().collect::<String>()),
            });
        }
        "p" => {
            let imgs = images_in(el);
            let text = collapse(&el.text().collect::<String>());
            if !text.is_empty() {
                out.push(HtmlBlock::Paragraph {
                    text,
                    links: links_in(el),
                });
            }
            out.extend(imgs);
        }
        "ul" | "ol" => {
            let mut items = Vec::new();
            for child in el.children() {
                if let Some(li) = ElementRef::wrap(child) {
                    if li.value().name() == "li" {
                        let text = collapse(&li.text().collect::<String>());
                        if !text.is_empty() {
                            items.push(text);
                        }
                        out.extend(images_in(li));
                    }
                }
            }
            if !items.is_empty() {
                out.push(HtmlBlock::List {
                    ordered: name == "ol",
                    items,
                });
            }
        }
        "blockquote" => {
            out.push(HtmlBlock::Quote {
                text: collapse(&el.text().collect::<String>()),
            });
        }
        "pre" => {
            let lang = el
                .select(&scraper::Selector::parse("code").unwrap())
                .next()
                .and_then(|c| c.value().attr("class"))
                .unwrap_or("")
                .to_string();
            out.push(HtmlBlock::Code {
                lang,
                text: el.text().collect::<String>(),
            });
        }
        "table" => {
            let (headers, rows) = parse_table(el);
            out.push(HtmlBlock::Table { headers, rows });
        }
        "dl" => {
            out.push(HtmlBlock::Meta {
                rows: parse_meta(el),
            });
        }
        "hr" => out.push(HtmlBlock::Rule),
        "img" => {
            if let Some(img) = image_from(el) {
                out.push(img);
            }
        }
        "figure" => {
            out.extend(images_in(el));
            if let Some(cap) = el
                .select(&scraper::Selector::parse("figcaption").unwrap())
                .next()
            {
                let text = collapse(&cap.text().collect::<String>());
                if !text.is_empty() {
                    out.push(HtmlBlock::Paragraph {
                        text,
                        links: links_in(cap),
                    });
                }
            }
        }
        "br" => {}
        _ if class.contains("callout") => {
            let title = el
                .select(&scraper::Selector::parse(".callout-title").unwrap())
                .next()
                .map(|n| collapse(&n.text().collect::<String>()))
                .unwrap_or_default();
            out.push(HtmlBlock::Callout {
                title,
                text: collapse(&el.text().collect::<String>()),
            });
        }
        "div" | "section" | "article" | "span" | "thead" | "tbody" | "body" | "html" => {
            walk_children(el, out);
        }
        _ => {
            let text = collapse(&el.text().collect::<String>());
            if !text.is_empty() {
                out.push(HtmlBlock::Paragraph {
                    text,
                    links: links_in(el),
                });
            } else {
                walk_children(el, out);
            }
        }
    }
}

fn parse_table(el: ElementRef<'_>) -> (Vec<String>, Vec<Vec<String>>) {
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    let tr_sel = scraper::Selector::parse("tr").unwrap();
    for tr in el.select(&tr_sel) {
        let mut cells = Vec::new();
        let mut header_row = false;
        for child in tr.children() {
            if let Some(cell) = ElementRef::wrap(child) {
                let name = cell.value().name();
                if name == "th" || name == "td" {
                    if name == "th" {
                        header_row = true;
                    }
                    cells.push(collapse(&cell.text().collect::<String>()));
                }
            }
        }
        if cells.is_empty() {
            continue;
        }
        if header_row && headers.is_empty() {
            headers = cells;
        } else {
            rows.push(cells);
        }
    }
    (headers, rows)
}

fn parse_meta(el: ElementRef<'_>) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let dt = scraper::Selector::parse("dt").unwrap();
    let dd = scraper::Selector::parse("dd").unwrap();
    let dts: Vec<String> = el
        .select(&dt)
        .map(|n| collapse(&n.text().collect::<String>()))
        .collect();
    let dds: Vec<String> = el
        .select(&dd)
        .map(|n| collapse(&n.text().collect::<String>()))
        .collect();
    for (i, key) in dts.into_iter().enumerate() {
        rows.push((key, dds.get(i).cloned().unwrap_or_default()));
    }
    rows
}

fn images_in(el: ElementRef<'_>) -> Vec<HtmlBlock> {
    let sel = scraper::Selector::parse("img").unwrap();
    el.select(&sel).filter_map(image_from).collect()
}

fn image_from(el: ElementRef<'_>) -> Option<HtmlBlock> {
    if el.value().name() != "img" {
        return None;
    }
    let key = el.value().attr("data-k").unwrap_or("").to_string();
    let src = el.value().attr("src").unwrap_or("").to_string();
    let alt = el.value().attr("alt").unwrap_or("").to_string();
    if key.is_empty() && src.is_empty() {
        return None;
    }
    Some(HtmlBlock::Image { key, src, alt })
}

fn links_in(el: ElementRef<'_>) -> Vec<(String, String)> {
    let sel = scraper::Selector::parse("a").unwrap();
    el.select(&sel)
        .filter_map(|a| {
            let href = a
                .value()
                .attr("href")
                .or_else(|| a.value().attr("title"))
                .unwrap_or("")
                .to_string();
            let label = collapse(&a.text().collect::<String>());
            if href.is_empty() {
                None
            } else {
                Some((label, href))
            }
        })
        .collect()
}

pub fn strip_duplicate_title(doc: &mut HtmlDoc, title: &str) {
    if title.is_empty() {
        return;
    }
    if let Some(HtmlBlock::Heading { text, .. }) = doc.blocks.first() {
        if collapse(text) == collapse(title) {
            doc.blocks.remove(0);
        }
    }
}

pub fn toc_entries(doc: &HtmlDoc) -> Vec<(u8, String, String)> {
    doc.blocks
        .iter()
        .filter_map(|b| match b {
            HtmlBlock::Heading { level, id, text } if *level <= 3 && !text.is_empty() => {
                Some((*level, id.clone(), text.clone()))
            }
            _ => None,
        })
        .collect()
}

pub fn reader_font_px(level: u8) -> f32 {
    match level {
        0 => 15.0,
        1 => 17.0,
        2 => 19.0,
        _ => 21.0,
    }
}

/// Body line height. Chinese needs a little more air than Latin at the same size.
pub fn reader_line_height(font_px: f32) -> f32 {
    (font_px * 1.78).round()
}

/// Text column, padding included. About 36 Chinese characters, the width long
/// reading stays comfortable at, and never wider than the window allows.
pub fn reader_column_width(font_px: f32) -> f32 {
    (font_px * 36.0 + 64.0).clamp(600.0, 760.0)
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3040}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff66}'..='\u{ff9d}'
    )
}

/// Characters a reader counts: each Chinese character, and each Latin word or number.
pub fn reading_units(text: &str) -> usize {
    let mut units = 0;
    let mut in_word = false;
    for c in text.chars() {
        if is_cjk(c) {
            units += 1;
            in_word = false;
        } else if c.is_alphanumeric() {
            if !in_word {
                units += 1;
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    units
}

/// Minutes for a text of `units`, at a pace between Chinese and English prose.
pub fn reading_minutes(units: usize) -> u32 {
    ((units as f32) / 400.0).ceil().max(1.0) as u32
}

/// Where the Chinese translation and the original text start inside one body.
/// 每日推荐 publishes both in the 「原文·译文」 version, translation first.
#[derive(Clone, Debug, PartialEq)]
pub struct LanguageParts {
    pub translation: String,
    pub original: String,
}

pub fn language_parts(doc: &HtmlDoc) -> Option<LanguageParts> {
    let heading = |names: &[&str]| {
        doc.blocks.iter().find_map(|b| match b {
            HtmlBlock::Heading { level, id, text } if *level <= 3 && names.contains(&text.trim()) => {
                Some(if id.is_empty() { text.clone() } else { id.clone() })
            }
            _ => None,
        })
    };
    let translation = heading(&["中文译文", "译文"])?;
    let original = heading(&["原文", "英文原文", "原文（英文）"])?;
    Some(LanguageParts { translation, original })
}

/// Split rendered Markdown so the translation and the original can be measured.
/// Each returned section starts at its own heading.
pub fn split_language_markdown(markdown: &str) -> Option<(String, String, String)> {
    let mut translation_at = None;
    let mut original_at = None;
    let mut offset = 0;
    for line in markdown.split_inclusive('\n') {
        if let Some(title) = markdown_heading_title(line) {
            if translation_at.is_none() && matches!(title, "中文译文" | "译文") {
                translation_at = Some(offset);
            } else if original_at.is_none() && matches!(title, "原文" | "英文原文" | "原文（英文）") {
                original_at = Some(offset);
            }
        }
        offset += line.len();
    }
    let translation_at = translation_at?;
    let original_at = original_at?;
    if original_at <= translation_at {
        return None;
    }
    Some((
        markdown[..translation_at].to_string(),
        markdown[translation_at..original_at].to_string(),
        markdown[original_at..].to_string(),
    ))
}

fn markdown_heading_title(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let marks = trimmed.bytes().take_while(|b| *b == b'#').count();
    if !(1..=3).contains(&marks) {
        return None;
    }
    let title = trimmed[marks..].trim();
    (!title.is_empty()).then_some(title)
}

/// The source note 每日推荐 puts before the text: author, original title, links.
/// It is shown as a quiet block, apart from the article itself.
pub fn split_source_note(doc: &HtmlDoc) -> (Vec<(String, String)>, Vec<HtmlBlock>) {
    let mut rows = Vec::new();
    let mut rest = Vec::new();
    let mut seen_text = false;
    for block in &doc.blocks {
        match block {
            HtmlBlock::Meta { rows: meta } if !seen_text => rows.extend(meta.iter().cloned()),
            HtmlBlock::Heading { level: 1, .. } if !seen_text => rest.push(block.clone()),
            other => {
                if !matches!(other, HtmlBlock::Heading { .. }) || seen_text || !rows.is_empty() {
                    seen_text = true;
                }
                rest.push(block.clone());
            }
        }
    }
    (rows, rest)
}

#[derive(Clone, Debug, PartialEq)]
pub struct TocJump {
    pub level: u8,
    pub id: String,
    pub title: String,
    pub y: f32,
}

/// Estimate each heading's vertical offset from the top of the reader scroll content.
pub fn heading_offsets(doc: &HtmlDoc, font_px: f32, chrome_h: f32) -> Vec<TocJump> {
    heading_offsets_with_images(doc, font_px, chrome_h, |_| None)
}

pub fn heading_offsets_with_images(
    doc: &HtmlDoc,
    font_px: f32,
    chrome_h: f32,
    image_height: impl Fn(&str) -> Option<(f32, f32)>,
) -> Vec<TocJump> {
    layout_offsets(doc, font_px, chrome_h, image_height).0
}

/// Estimated height of the reader scroll content, including the measured lead.
pub fn content_height_with_images(
    doc: &HtmlDoc,
    font_px: f32,
    chrome_h: f32,
    image_height: impl Fn(&str) -> Option<(f32, f32)>,
) -> f32 {
    layout_offsets(doc, font_px, chrome_h, image_height).1
}

fn layout_offsets(
    doc: &HtmlDoc,
    font_px: f32,
    chrome_h: f32,
    image_height: impl Fn(&str) -> Option<(f32, f32)>,
) -> (Vec<TocJump>, f32) {
    let lh = reader_line_height(font_px);
    let column = reader_column_width(font_px) - 64.0;
    let mut y = chrome_h.max(0.0);
    let mut out = Vec::new();
    for block in &doc.blocks {
        match block {
            HtmlBlock::Heading { level, id, text } => {
                if *level <= 3 && !text.is_empty() {
                    out.push(TocJump {
                        level: *level,
                        id: if id.is_empty() { text.clone() } else { id.clone() },
                        title: text.clone(),
                        y,
                    });
                }
                let heading_px = heading_px(font_px, *level);
                y += wrap_lines_in(text, heading_px, column) * (heading_px * 1.4).round() + 30.0;
            }
            HtmlBlock::Paragraph { text, .. } => {
                y += wrap_lines_in(text, font_px, column) * lh + 15.0;
            }
            HtmlBlock::List { items, .. } => {
                for item in items {
                    y += wrap_lines_in(item, font_px, column - 28.0) * lh + 6.0;
                }
                y += 12.0;
            }
            HtmlBlock::Quote { text } => y += wrap_lines_in(text, font_px, column - 28.0) * lh + 28.0,
            HtmlBlock::Code { text, .. } => {
                y += text.lines().count().max(1) as f32 * (font_px * 1.5) + 36.0;
            }
            HtmlBlock::Table { headers, rows } => {
                let cols = headers.len().max(rows.first().map(|r| r.len()).unwrap_or(1)).max(1) as f32;
                let cell_font = font_px;
                let mut table_h = 0.0;
                if !headers.is_empty() {
                    let lines = headers
                        .iter()
                        .map(|c| wrap_lines_in(c, cell_font, column / cols))
                        .fold(1.0, f32::max);
                    table_h += lines * lh + 8.0;
                }
                for row in rows {
                    let lines = row
                        .iter()
                        .map(|c| wrap_lines_in(c, cell_font, column / cols))
                        .fold(1.0, f32::max);
                    table_h += lines * lh + 8.0;
                }
                y += table_h + 12.0;
            }
            HtmlBlock::Meta { rows } => y += rows.len() as f32 * 22.0 + 12.0,
            HtmlBlock::Image { key, src, alt } => {
                let lookup = if key.is_empty() { src.as_str() } else { key.as_str() };
                let drawn = image_height(lookup)
                    .map(|(w, h)| {
                        if w > 1.0 {
                            (h * (column / w).min(1.0)).max(80.0)
                        } else {
                            h.max(80.0)
                        }
                    })
                    .unwrap_or(240.0);
                y += drawn + if alt.is_empty() { 28.0 } else { 48.0 };
            }
            HtmlBlock::Rule => y += 16.0,
            HtmlBlock::Callout { text, .. } => y += wrap_lines_in(text, font_px, column) * lh + 28.0,
        }
    }
    (out, y)
}

pub fn apply_toc_jump(jumps: &[TocJump], needle: &str) -> Option<f32> {
    jumps
        .iter()
        .find(|j| j.id == needle || j.title == needle)
        .map(|j| j.y)
}

pub fn active_heading(jumps: &[TocJump], scroll_y: f32) -> Option<&TocJump> {
    let mut current = jumps.first();
    for jump in jumps {
        if jump.y <= scroll_y + 28.0 {
            current = Some(jump);
        } else {
            break;
        }
    }
    current
}

pub fn heading_px(font_px: f32, level: u8) -> f32 {
    match level {
        0 | 1 => font_px + 7.0,
        2 => font_px + 4.0,
        _ => font_px + 1.0,
    }
}

fn wrap_lines_in(text: &str, font_px: f32, column_w: f32) -> f32 {
    let units: f32 = text
        .chars()
        .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
        .sum();
    let per_line = (column_w / font_px.max(1.0)).max(8.0);
    (units / per_line).ceil().max(1.0)
}

pub fn html_to_markdown(html: &str) -> String {
    let doc = parse_html(html);
    let mut out = String::new();
    // Re-parse so inline markup can be recovered from the original HTML.
    let wrapped = format!("<div id=\"df-root\">{html}</div>");
    let parsed = Html::parse_fragment(&wrapped);
    if let Some(root) = parsed
        .select(&scraper::Selector::parse("#df-root").unwrap())
        .next()
    {
        emit_markdown_children(root, &mut out);
    }
    if out.trim().is_empty() {
        doc.visible_text()
    } else {
        out
    }
}

fn emit_markdown_children(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                let text = t.trim();
                if !text.is_empty() {
                    out.push_str(&escape_md(text));
                    out.push_str("\n\n");
                }
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    emit_markdown_element(child_el, out);
                }
            }
            _ => {}
        }
    }
}

fn emit_markdown_element(el: ElementRef<'_>, out: &mut String) {
    let name = el.value().name();
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let n = name.as_bytes()[1] - b'0';
            out.push_str(&"#".repeat(n as usize));
            out.push(' ');
            out.push_str(&inline_markdown(el));
            out.push_str("\n\n");
        }
        "p" => {
            let imgs = images_in(el);
            let text = inline_markdown(el);
            if !text.trim().is_empty() {
                out.push_str(text.trim());
                out.push_str("\n\n");
            }
            for img in imgs {
                if let HtmlBlock::Image { key, src, alt } = img {
                    let target = if !key.is_empty() {
                        format!("img:{key}")
                    } else {
                        src
                    };
                    out.push_str(&format!("![{alt}]({target})\n\n"));
                }
            }
        }
        "ul" | "ol" => {
            let ordered = name == "ol";
            let mut i = 1;
            for child in el.children() {
                if let Some(li) = ElementRef::wrap(child) {
                    if li.value().name() == "li" {
                        if ordered {
                            out.push_str(&format!("{i}. "));
                            i += 1;
                        } else {
                            out.push_str("- ");
                        }
                        out.push_str(inline_markdown(li).trim());
                        out.push('\n');
                    }
                }
            }
            out.push('\n');
        }
        "blockquote" => {
            for line in inline_markdown(el).lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        "pre" => {
            out.push_str("```\n");
            out.push_str(&el.text().collect::<String>());
            out.push_str("\n```\n\n");
        }
        "table" => {
            let (headers, rows) = parse_table(el);
            if !headers.is_empty() {
                out.push_str("| ");
                out.push_str(&headers.join(" | "));
                out.push_str(" |\n| ");
                out.push_str(&headers.iter().map(|_| "---").collect::<Vec<_>>().join(" | "));
                out.push_str(" |\n");
            }
            for row in rows {
                out.push_str("| ");
                out.push_str(&row.join(" | "));
                out.push_str(" |\n");
            }
            out.push('\n');
        }
        "dl" => {
            for (k, v) in parse_meta(el) {
                out.push_str(&format!("**{k}** {v}\n\n"));
            }
        }
        "hr" => out.push_str("---\n\n"),
        "img" => {
            if let Some(HtmlBlock::Image { key, src, alt }) = image_from(el) {
                let target = if !key.is_empty() {
                    format!("img:{key}")
                } else {
                    src
                };
                out.push_str(&format!("![{alt}]({target})\n\n"));
            }
        }
        "br" => out.push('\n'),
        "div" | "section" | "article" | "figure" | "body" | "html" => emit_markdown_children(el, out),
        _ => {
            let text = inline_markdown(el);
            if !text.trim().is_empty() {
                out.push_str(text.trim());
                out.push_str("\n\n");
            } else {
                emit_markdown_children(el, out);
            }
        }
    }
}

fn inline_markdown(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&escape_md(t)),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    let name = child_el.value().name();
                    match name {
                        "strong" | "b" => {
                            out.push_str("**");
                            out.push_str(inline_markdown(child_el).trim());
                            out.push_str("**");
                        }
                        "em" | "i" => {
                            out.push('*');
                            out.push_str(inline_markdown(child_el).trim());
                            out.push('*');
                        }
                        "code" => {
                            out.push('`');
                            out.push_str(&child_el.text().collect::<String>());
                            out.push('`');
                        }
                        "a" => {
                            let href = child_el
                                .value()
                                .attr("href")
                                .or_else(|| child_el.value().attr("title"))
                                .unwrap_or("");
                            let label = inline_markdown(child_el);
                            if href.is_empty() {
                                out.push_str(&label);
                            } else {
                                // Keep the sentence intact. An arrow after every
                                // link turns a sourced paragraph into a row of marks.
                                let shown = label.trim();
                                out.push_str(&format!("[{shown}]({href})"));
                            }
                        }
                        "br" => out.push('\n'),
                        "img" => {}
                        "ul" | "ol" | "p" | "div" => {
                            out.push(' ');
                            out.push_str(inline_markdown(child_el).trim());
                        }
                        _ => out.push_str(&inline_markdown(child_el)),
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn escape_md(text: &str) -> String {
    text.replace('\\', "\\\\")
}

pub fn extract_plain_html_text(html: &str) -> String {
    let doc = Html::parse_fragment(html);
    collapse(&doc.root_element().text().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_headings_paragraphs_tables_and_images() {
        let html = r#"
            <h1 id="t">标题</h1>
            <p>第一段 <strong>加粗</strong> 和 <a href="https://example.test">链接</a></p>
            <ul><li>一项</li><li>二项</li></ul>
            <table><thead><tr><th>A</th><th>B</th></tr></thead>
            <tbody><tr><td>1</td><td>2</td></tr></tbody></table>
            <p><img data-k="abc" alt="图注" class="rimg"></p>
            <blockquote><p>引用文字</p></blockquote>
        "#;
        let doc = parse_html(html);
        let visible = doc.visible_text();
        assert!(visible.contains("标题"));
        assert!(visible.contains("第一段 加粗 和 链接"));
        assert!(visible.contains("一项"));
        assert!(visible.contains("A B"));
        assert!(visible.contains("1 2"));
        assert!(visible.contains("引用文字"));
        assert_eq!(doc.image_keys(), vec!["abc".to_string()]);
        assert!(doc.blocks.iter().any(|b| matches!(b, HtmlBlock::Table { .. })));
    }

    #[test]
    fn heading_offsets_increase_and_jump_maps_to_later_heading() {
        let doc = parse_html("<h2 id=\"a\">第一章</h2><p>一段足够长的正文，用来把后面的标题推下去。</p><h2 id=\"b\">第二章</h2><p>结尾。</p>");
        let jumps = heading_offsets(&doc, 16.0, 120.0);
        assert_eq!(jumps.len(), 2);
        assert!(jumps[1].y > jumps[0].y);
        let y = apply_toc_jump(&jumps, "b").unwrap();
        assert_eq!(y, jumps[1].y);
        assert_eq!(reader_font_px(0), 15.0);
        assert_eq!(reader_font_px(3), 21.0);
        let small = heading_offsets(&doc, 14.0, 120.0);
        let large = heading_offsets(&doc, 20.0, 120.0);
        assert!(large[1].y > small[1].y);
        let with_image = parse_html("<h2 id=\"a\">图前</h2><p><img data-k=\"pic\" alt=\"图\"></p><h2 id=\"b\">图后</h2>");
        let tall = heading_offsets_with_images(&with_image, 16.0, 80.0, |_| Some((740.0, 400.0)));
        let short = heading_offsets_with_images(&with_image, 16.0, 80.0, |_| Some((740.0, 120.0)));
        assert!(tall[1].y > short[1].y);
    }

    #[test]
    fn reading_measure_and_pace_follow_the_text() {
        assert_eq!(reader_line_height(17.0), 30.0);
        let column = reader_column_width(17.0);
        assert!((600.0..=760.0).contains(&column));
        assert!(reader_column_width(21.0) >= column);
        // Chinese counts per character, Latin per word.
        assert_eq!(reading_units("编码智能体 agentic 系统，2026 年。"), 10);
        assert_eq!(reading_units("，。"), 0);
        assert_eq!(reading_units(""), 0);
        assert_eq!(reading_minutes(0), 1);
        assert_eq!(reading_minutes(401), 2);
    }

    #[test]
    fn a_body_with_translation_and_original_offers_both_anchors() {
        let doc = parse_html("<h1>题</h1><h2 id=\"h-中文译文\">中文译文</h2><p>译文</p><h2 id=\"h-原文\">原文</h2><p>Text</p>");
        let parts = language_parts(&doc).unwrap();
        assert_eq!((parts.translation.as_str(), parts.original.as_str()), ("h-中文译文", "h-原文"));
        assert!(language_parts(&parse_html("<h2>中文译文</h2><p>只有译文</p>")).is_none());
        // A heading that merely mentions 原文 is not the section.
        assert!(language_parts(&parse_html("<h2>中文译文</h2><h2>原文链接整理</h2>")).is_none());
        let md = html_to_markdown("<h2>中文译文</h2><p>译文</p><h2>原文</h2><p>Text</p>");
        let (before, zh, en) = split_language_markdown(&md).unwrap();
        assert!(before.trim().is_empty());
        assert!(zh.starts_with("## 中文译文"));
        assert!(en.starts_with("## 原文"));
        assert!(split_language_markdown("## 中文译文\n\n只有译文\n").is_none());
        let linked = html_to_markdown(r#"<p>见 <a href="https://example.test">来源</a>。</p>"#);
        assert!(linked.contains("[来源](https://example.test)"), "{linked}");
        assert!(!linked.contains('↗'), "{linked}");
    }

    #[test]
    fn the_source_note_is_separated_from_the_article() {
        let doc = parse_html("<h1>题</h1><dl><div><dt>作者</dt><dd>甲</dd></div></dl><p>正文</p><dl><div><dt>附表</dt><dd>乙</dd></div></dl>");
        let (rows, rest) = split_source_note(&doc);
        assert_eq!(rows, vec![("作者".to_string(), "甲".to_string())]);
        assert_eq!(rest.len(), 3, "title, body and the later list stay in the article");
        let (none, all) = split_source_note(&parse_html("<p>正文</p>"));
        assert!(none.is_empty() && all.len() == 1);
    }

    #[test]
    fn content_height_covers_the_last_heading_and_grows_with_images() {
        let doc = parse_html("<h2 id=\"a\">中文译文</h2><p>一段译文。</p><h2 id=\"b\">原文</h2><p>Original.</p>");
        let jumps = heading_offsets(&doc, 17.0, 200.0);
        let height = content_height_with_images(&doc, 17.0, 200.0, |_| None);
        assert!(height > jumps.last().unwrap().y);
        let with_image = parse_html("<h2 id=\"a\">图前</h2><p><img data-k=\"pic\" alt=\"图\"></p><h2 id=\"b\">图后</h2>");
        let tall = content_height_with_images(&with_image, 17.0, 80.0, |_| Some((740.0, 400.0)));
        let short = content_height_with_images(&with_image, 17.0, 80.0, |_| Some((740.0, 120.0)));
        assert!(tall > short);
    }
}
