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
    let dds: Vec<String> = el.select(&dd).map(meta_dd_text).collect();
    for (i, key) in dts.into_iter().enumerate() {
        rows.push((key, dds.get(i).cloned().unwrap_or_default()));
    }
    rows
}

/// Publisher notes sometimes shorten a long archive URL with an ellipsis.
/// The `title` or `href` still holds the address a reader needs.
fn meta_dd_text(dd: ElementRef<'_>) -> String {
    let visible = collapse(&dd.text().collect::<String>());
    if !abbreviated_display(&visible) {
        return visible;
    }
    let sel = scraper::Selector::parse("a").unwrap();
    let Some(link) = dd.select(&sel).next() else {
        return visible;
    };
    let title = link.value().attr("title").unwrap_or("").trim();
    let href = link.value().attr("href").unwrap_or("").trim();
    let full = if title.starts_with("http://") || title.starts_with("https://") {
        title
    } else {
        href
    };
    display_source_url(full).unwrap_or(visible)
}

fn abbreviated_display(text: &str) -> bool {
    text.contains('…') || text.contains("...")
}

/// Show a source URL without the scheme, matching the quieter note style.
pub fn display_source_url(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

/// A source-note value that can be opened: a full URL, or a host and path.
pub fn source_href(value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with("https://") || value.starts_with("http://") {
        return Some(value.to_string());
    }
    if value.contains(' ') || !value.contains('.') {
        return None;
    }
    if value.contains('/') || value.starts_with("www.") {
        Some(format!("https://{value}"))
    } else {
        None
    }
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
    let mut i = 0;
    while i < doc.blocks.len() {
        match &doc.blocks[i] {
            HtmlBlock::Heading { text, level, .. }
                if *level == 1 || heading_repeats_title(text, title) || text.trim() == "正文" =>
            {
                doc.blocks.remove(i);
            }
            HtmlBlock::Heading { .. } | HtmlBlock::Meta { .. } | HtmlBlock::Rule => i += 1,
            HtmlBlock::Quote { text } if text.trim_start().starts_with("说明") => i += 1,
            HtmlBlock::Paragraph { text, .. } if text.trim_start().starts_with("说明") => i += 1,
            _ => break,
        }
    }
}

/// Drop opening Markdown headings that only restate the article title, so a
/// following 「说明」 note can still be folded on the first screen.
pub fn strip_opening_restated_headings(markdown: &str, title: &str) -> String {
    if title.is_empty() {
        return markdown.to_string();
    }
    let mut out = String::new();
    let mut scanning = true;
    for line in markdown.split_inclusive('\n') {
        if scanning {
            let raw = line.trim_end_matches(['\r', '\n']);
            if raw.trim().is_empty() {
                out.push_str(line);
                continue;
            }
            if let Some(text) = markdown_heading_text(raw) {
                let level = raw.trim().chars().take_while(|c| *c == '#').count();
                if level == 1
                    || heading_repeats_title(text, title)
                    || text == "正文"
                    || text == "中文摘要"
                    || text == "摘要"
                {
                    continue;
                }
                out.push_str(line);
                continue;
            }
            scanning = false;
        }
        out.push_str(line);
    }
    out
}

fn markdown_heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    trimmed[hashes..].strip_prefix(' ').map(str::trim)
}

/// A body heading that restates the article title, including a translated
/// subtitle after the source title: 「Long Live Anna's Archive：声援…」,
/// or the title with a site prefix removed: 「新智元：RSA…」.
pub fn heading_repeats_title(heading: &str, title: &str) -> bool {
    let heading = collapse(heading);
    let title = collapse(title);
    if title.is_empty() || heading.is_empty() {
        return false;
    }
    if heading == title {
        return true;
    }
    if let Some(rest) = heading.strip_prefix(&title) {
        if starts_with_title_break(rest) {
            return true;
        }
    }
    heading.chars().count() >= 4 && title_suffix_repeats(&title, &heading)
}

fn title_suffix_repeats(title: &str, heading: &str) -> bool {
    let Some(prefix) = title.strip_suffix(heading) else {
        return false;
    };
    let prefix = prefix.trim_end();
    prefix.ends_with('：')
        || prefix.ends_with(':')
        || prefix.ends_with('—')
        || prefix.ends_with('–')
        || prefix.ends_with('-')
        || prefix.ends_with('｜')
        || prefix.ends_with('|')
}

/// Drop leftover extract chrome that sits between the editor note and the
/// article: a 「正文」 label, a missing cover, a publisher byline, or the
/// note's own title restated as the first body line.
pub fn strip_opening_extract_chrome(markdown: &str, title: &str) -> String {
    let mut lines: Vec<&str> = markdown.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i].trim_end_matches(['\r', '\n']);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if opening_chrome_line(trimmed) {
            lines.remove(i);
            continue;
        }
        if markdown_heading_text(trimmed).is_some() {
            i += 1;
            continue;
        }
        if let Some(rest) = strip_restated_lead_line(trimmed, title) {
            if rest.is_empty() {
                lines.remove(i);
                continue;
            }
            let owned = format!("{rest}\n");
            let mut out = String::new();
            for (n, line) in lines.iter().enumerate() {
                if n == i {
                    out.push_str(&owned);
                } else {
                    out.push_str(line);
                }
            }
            return out;
        }
        break;
    }
    lines.concat()
}

fn opening_chrome_line(line: &str) -> bool {
    if markdown_heading_text(line).is_some_and(|text| text == "正文") {
        return true;
    }
    if matches!(line, "---" | "***" | "___" | "封面" | "封面图" | "视频封面") {
        return true;
    }
    if let Some(alt) = markdown_image_alt(line) {
        return alt.is_empty() || placeholder_cover_alt(alt);
    }
    if reader_chrome_line(line) {
        return true;
    }
    let chars = line.chars().count();
    chars <= 12 && (line.ends_with("报道") || line.ends_with("讯"))
}

/// Cover labels and "see the original tab" pointers are extract chrome, not
/// the article. Drop them wherever they sit so a missing image cannot become
/// a heading on the first screen.
pub fn strip_reader_chrome(markdown: &str) -> String {
    let mut out = String::new();
    for line in markdown.split_inclusive('\n') {
        if reader_chrome_line(line.trim()) {
            continue;
        }
        out.push_str(line);
    }
    out
}

pub fn placeholder_cover_alt(alt: &str) -> bool {
    matches!(alt.trim(), "封面" | "封面图" | "视频封面" | "cover" | "Cover")
}

pub fn markdown_image_target(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = line.strip_prefix("![")?;
    let end = rest.find("](")?;
    let target = rest[end + 2..].strip_suffix(')')?;
    Some(target.trim())
}

fn reader_chrome_line(line: &str) -> bool {
    let plain = unwrap_markup_line(line);
    if plain.is_empty() {
        return false;
    }
    if matches!(plain.as_str(), "封面" | "封面图" | "视频封面") {
        return true;
    }
    let compact: String = plain
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '（' | '）' | '(' | ')' | '。' | '.' | '「' | '」'))
        .collect();
    compact.contains("请在原帖观看")
        || compact.contains("见原网页")
        || compact.contains("完整英文原文见")
        || (compact.contains("完整") && compact.contains("原网页") && compact.chars().count() <= 24)
}

fn unwrap_markup_line(line: &str) -> String {
    let mut text = line.trim().trim_start_matches('>').trim().to_string();
    for mark in ["**", "__", "*", "_"] {
        if text.starts_with(mark) && text.ends_with(mark) && text.len() > mark.len() * 2 {
            text = text[mark.len()..text.len() - mark.len()].trim().to_string();
        }
    }
    text
}

pub fn markdown_image_alt(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = line.strip_prefix("![")?;
    let end = rest.find(']')?;
    Some(rest[..end].trim())
}

fn strip_restated_lead_line(line: &str, title: &str) -> Option<String> {
    if title.is_empty() || markdown_heading_text(line).is_some() {
        return None;
    }
    let mut parts = line.splitn(2, '\n');
    let first = parts.next()?.trim();
    if !heading_repeats_title(first, title) {
        return None;
    }
    Some(parts.next().unwrap_or("").trim().to_string())
}

fn starts_with_title_break(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.starts_with('：')
        || rest.starts_with(':')
        || rest.starts_with('—')
        || rest.starts_with('–')
        || rest.starts_with('-')
        || rest.starts_with('｜')
        || rest.starts_with('|')
}

/// Pull a leading editor note out of the article so the first screen can keep
/// it to two lines. The note is the quoted 「说明」 block at the top.
pub fn split_lead_editor_note(markdown: &str) -> Option<(String, String)> {
    let trimmed = markdown.trim_start();
    if !trimmed.starts_with('>') {
        return None;
    }
    let mut note = Vec::new();
    let mut consumed = markdown.len() - trimmed.len();
    let mut saw_label = false;
    let lines: Vec<&str> = trimmed.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let raw = line.trim_end_matches(['\r', '\n']);
        if raw.starts_with('>') {
            let text = raw.trim_start_matches('>').trim();
            if !saw_label {
                if !(text.starts_with("说明：") || text.starts_with("说明:")) {
                    return None;
                }
                saw_label = true;
            }
            if !text.is_empty() {
                note.push(text.to_string());
            }
            consumed += line.len();
            i += 1;
            continue;
        }
        if raw.trim().is_empty() {
            // A blank line inside the quoted note, or between the label and its list.
            let next = lines[i + 1..].iter().map(|line| line.trim()).find(|line| !line.is_empty());
            if saw_label && next.is_some_and(|line| line.starts_with('>')) {
                consumed += line.len();
                i += 1;
                continue;
            }
            consumed += line.len();
            break;
        }
        break;
    }
    if !saw_label || note.is_empty() {
        return None;
    }
    Some((note.join("\n"), markdown[consumed..].trim_start().to_string()))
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

/// Editor notes arrive as a plain paragraph in some versions and as a quote in
/// others. Show both as a note, so switching versions does not change the voice.
/// A bare 「说明：」 is only the label; the list that follows belongs in the same note.
pub fn note_editor_paragraphs(markdown: &str) -> String {
    let blocks: Vec<&str> = markdown.split_inclusive("\n\n").collect();
    let mut out = String::new();
    let mut fence = false;
    let mut i = 0;
    while i < blocks.len() {
        let block = blocks[i];
        let trimmed = block.trim_start();
        if trimmed.starts_with("```") {
            fence = !fence;
        }
        let note = !fence
            && !trimmed.starts_with('>')
            && !trimmed.starts_with('#')
            && (trimmed.starts_with("说明：") || trimmed.starts_with("说明:"));
        if note {
            quote_markdown_block(&mut out, block);
            let bare = matches!(trimmed.trim(), "说明：" | "说明:");
            i += 1;
            if bare {
                while i < blocks.len() {
                    let next = blocks[i].trim_start();
                    if next.trim().is_empty() {
                        i += 1;
                        continue;
                    }
                    if !markdown_list_block(next) {
                        break;
                    }
                    quote_markdown_block(&mut out, blocks[i]);
                    i += 1;
                }
            }
        } else {
            out.push_str(block);
            i += 1;
        }
    }
    out
}

fn quote_markdown_block(out: &mut String, block: &str) {
    for (i, line) in block.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str("> ");
            out.push_str(line);
        }
    }
    if block.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    if block.ends_with("\n\n") && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn markdown_list_block(trimmed: &str) -> bool {
    let first = trimmed.lines().next().unwrap_or("").trim_start();
    first.starts_with("- ")
        || first.starts_with("* ")
        || first
            .split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Let a long source URL break after punctuation, and leave Chinese words intact.
pub fn soft_wrap_source(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut run = 0usize;
    for c in value.chars() {
        out.push(c);
        let urlish = c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '?' | '&' | '=' | '%' | '.' | ':' | '#' | '~');
        if urlish {
            run += 1;
            if matches!(c, '/' | '-' | '_' | '?' | '&' | '=') || run >= 16 {
                out.push('\u{200b}');
                run = 0;
            }
        } else {
            run = 0;
        }
    }
    out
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
/// Real articles also use headings such as 「演讲中文全文翻译」 and 「英文文字稿」.
#[derive(Clone, Debug, PartialEq)]
pub struct LanguageParts {
    pub translation: String,
    pub original: String,
    pub translation_label: String,
    pub original_label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LanguageRole {
    Translation,
    Original,
}

fn language_role(title: &str) -> Option<LanguageRole> {
    let title = title.trim();
    if title.is_empty() || title.contains("原文链接") {
        return None;
    }
    let translation = matches!(title, "中文译文" | "译文")
        || title.contains("中文译文")
        || title.contains("中文翻译")
        || title.contains("中文全文翻译");
    let original = matches!(title, "原文" | "英文原文" | "原文（英文）")
        || title.contains("英文文字稿")
        || title.contains("英文原文")
        || title.contains("英文字幕");
    match (translation, original) {
        (true, false) => Some(LanguageRole::Translation),
        (false, true) => Some(LanguageRole::Original),
        _ => None,
    }
}

fn language_chip_label(title: &str, role: LanguageRole) -> String {
    let title = title.trim();
    match role {
        LanguageRole::Translation if matches!(title, "中文译文" | "译文") || title.ends_with("中文译文") => {
            "中文译文".into()
        }
        LanguageRole::Translation => "中文翻译".into(),
        LanguageRole::Original if matches!(title, "原文" | "英文原文" | "原文（英文）") => "原文".into(),
        LanguageRole::Original => "英文".into(),
    }
}

fn heading_anchor(id: &str, text: &str) -> String {
    if id.is_empty() { text.to_string() } else { id.to_string() }
}

pub fn language_parts(doc: &HtmlDoc) -> Option<LanguageParts> {
    let mut translation = None;
    let mut original = None;
    for block in &doc.blocks {
        let HtmlBlock::Heading { level, id, text } = block else { continue };
        if *level > 3 {
            continue;
        }
        match language_role(text) {
            Some(LanguageRole::Translation) if translation.is_none() => {
                translation = Some((heading_anchor(id, text), text.trim().to_string()));
            }
            Some(LanguageRole::Original) if translation.is_some() && original.is_none() => {
                original = Some((heading_anchor(id, text), text.trim().to_string()));
            }
            _ => {}
        }
    }
    let (translation, translation_title) = translation?;
    let (original, original_title) = original?;
    Some(LanguageParts {
        translation,
        original,
        translation_label: language_chip_label(&translation_title, LanguageRole::Translation),
        original_label: language_chip_label(&original_title, LanguageRole::Original),
    })
}

/// The same share of the way through the other language section.
/// A reader in the middle of the translation lands in the middle of the original,
/// and pressing again returns to the same place.
pub fn language_counterpart(scroll_y: f32, translation_y: f32, original_y: f32, content_h: f32) -> Option<f32> {
    if original_y <= translation_y + 1.0 || content_h <= original_y + 1.0 {
        return None;
    }
    let translation_span = (original_y - translation_y).max(1.0);
    let original_span = (content_h - original_y).max(1.0);
    if scroll_y + 8.0 >= original_y {
        let ratio = ((scroll_y - original_y) / original_span).clamp(0.0, 1.0);
        Some(translation_y + ratio * translation_span)
    } else {
        let into = (scroll_y - translation_y).max(0.0);
        let ratio = (into / translation_span).clamp(0.0, 1.0);
        Some(original_y + ratio * original_span)
    }
}

/// Split rendered Markdown so the translation and the original can be measured.
/// Each returned section starts at its own heading.
pub fn split_language_markdown(markdown: &str) -> Option<(String, String, String)> {
    let mut translation_at = None;
    let mut original_at = None;
    let mut offset = 0;
    for line in markdown.split_inclusive('\n') {
        if let Some(title) = markdown_heading_title(line) {
            match language_role(title) {
                Some(LanguageRole::Translation) if translation_at.is_none() => {
                    translation_at = Some(offset);
                }
                Some(LanguageRole::Original) if translation_at.is_some() && original_at.is_none() => {
                    original_at = Some(offset);
                }
                _ => {}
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
        assert_eq!((parts.translation_label.as_str(), parts.original_label.as_str()), ("中文译文", "原文"));
        assert!(language_parts(&parse_html("<h2>中文译文</h2><p>只有译文</p>")).is_none());
        // A heading that merely mentions 原文 is not the section.
        assert!(language_parts(&parse_html("<h2>中文译文</h2><h2>原文链接整理</h2>")).is_none());
        let spoken = parse_html(
            "<h2 id=\"zh\">二、演讲中文全文翻译</h2><p>译文</p><h2 id=\"en\">三、英文文字稿（YouTube 自动字幕）</h2><p>Text</p>",
        );
        let spoken = language_parts(&spoken).unwrap();
        assert_eq!((spoken.translation.as_str(), spoken.original.as_str()), ("zh", "en"));
        assert_eq!((spoken.translation_label.as_str(), spoken.original_label.as_str()), ("中文翻译", "英文"));
        let md = html_to_markdown("<h2>中文译文</h2><p>译文</p><h2>原文</h2><p>Text</p>");
        let (before, zh, en) = split_language_markdown(&md).unwrap();
        assert!(before.trim().is_empty());
        assert!(zh.starts_with("## 中文译文"));
        assert!(en.starts_with("## 原文"));
        assert!(split_language_markdown("## 中文译文\n\n只有译文\n").is_none());
        let spoken_md = "## 二、演讲中文全文翻译\n\n译文\n\n## 三、英文文字稿\n\nText\n";
        let (_, zh, en) = split_language_markdown(spoken_md).unwrap();
        assert!(zh.starts_with("## 二、演讲中文全文翻译"));
        assert!(en.starts_with("## 三、英文文字稿"));
        let linked = html_to_markdown(r#"<p>见 <a href="https://example.test">来源</a>。</p>"#);
        assert!(linked.contains("[来源](https://example.test)"), "{linked}");
        assert!(!linked.contains('↗'), "{linked}");
        // Halfway through a 200px translation lands halfway through a 300px original.
        let into_original = language_counterpart(200.0, 100.0, 300.0, 600.0).unwrap();
        assert!((into_original - 450.0).abs() < 0.1, "{into_original}");
        let back = language_counterpart(into_original, 100.0, 300.0, 600.0).unwrap();
        assert!((back - 200.0).abs() < 0.1, "{back}");
        // Above the translation, the jump starts at the original heading.
        assert_eq!(language_counterpart(20.0, 100.0, 300.0, 600.0), Some(300.0));
        assert!(language_counterpart(10.0, 300.0, 100.0, 600.0).is_none());
    }

    #[test]
    fn the_source_note_is_separated_from_the_article() {
        let doc = parse_html("<h1>题</h1><dl><div><dt>作者</dt><dd>甲</dd></div></dl><p>正文</p><dl><div><dt>附表</dt><dd>乙</dd></div></dl>");
        let (rows, rest) = split_source_note(&doc);
        assert_eq!(rows, vec![("作者".to_string(), "甲".to_string())]);
        assert_eq!(rest.len(), 3, "title, body and the later list stay in the article");
        let (none, all) = split_source_note(&parse_html("<p>正文</p>"));
        assert!(none.is_empty() && all.len() == 1);
        let abbreviated = parse_html(
            r#"<dl><div><dt>原文归档</dt><dd><a href="https://drive.google.com/file/d/15u4Dxga6ydPh3DQbdIg5xoRtsDqp0wSc/view" title="https://drive.google.com/file/d/15u4Dxga6ydPh3DQbdIg5xoRtsDqp0wSc/view">drive.google.com/file/d/15u4Dxga6ydPh3DQ…</a></dd></div></dl>"#,
        );
        let (rows, _) = split_source_note(&abbreviated);
        assert_eq!(
            rows,
            vec![(
                "原文归档".to_string(),
                "drive.google.com/file/d/15u4Dxga6ydPh3DQbdIg5xoRtsDqp0wSc/view".to_string()
            )]
        );
        assert_eq!(
            source_href("drive.google.com/file/d/15u4Dxga6ydPh3DQbdIg5xoRtsDqp0wSc/view").as_deref(),
            Some("https://drive.google.com/file/d/15u4Dxga6ydPh3DQbdIg5xoRtsDqp0wSc/view")
        );
        assert!(source_href("微信公众号「新智元」").is_none());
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

    #[test]
    fn editor_notes_read_as_quotes_and_source_urls_break_without_splitting_chinese() {
        let noted = note_editor_paragraphs("说明：全文逐段翻译。\n\n正文仍是正文。\n\n> 说明：已经是引用。\n");
        assert!(noted.contains("> 说明：全文逐段翻译。"), "{noted}");
        assert!(noted.contains("正文仍是正文。"), "{noted}");
        assert!(noted.contains("> 说明：已经是引用。"), "{noted}");
        assert!(!noted.contains("> > 说明"), "{noted}");
        let listed = note_editor_paragraphs("说明：\n\n1. 第一条说明。\n2. 第二条说明。\n\n---\n\n## 正文\n\n正文仍是正文。\n");
        assert!(listed.contains("> 说明："), "{listed}");
        assert!(listed.contains("> 1. 第一条说明。"), "{listed}");
        assert!(listed.contains("> 2. 第二条说明。"), "{listed}");
        assert!(listed.contains("## 正文"), "{listed}");
        assert!(!listed.contains("> ## 正文"), "{listed}");
        assert!(listed.contains("正文仍是正文。"), "{listed}");
        assert!(!listed.contains("> 正文仍是正文。"), "{listed}");
        let from_html = note_editor_paragraphs(&html_to_markdown(
            "<p>说明：</p><ol><li>第一条说明。</li><li>第二条说明。</li></ol><hr /><h2>正文</h2><p>正文仍是正文。</p>",
        ));
        assert!(from_html.contains("> 说明："), "{from_html}");
        assert!(from_html.contains("第一条说明。"), "{from_html}");
        assert!(from_html.lines().any(|line| line.starts_with("> ") && line.contains("第一条说明。")), "{from_html}");
        assert!(!from_html.contains("> 正文仍是正文。"), "{from_html}");
        assert!(heading_repeats_title("Long Live Anna's Archive：声援被关停的影子图书馆", "Long Live Anna's Archive"));
        assert!(heading_repeats_title("Gary Vaynerchuk：社交媒体已死", "Gary Vaynerchuk：社交媒体已死"));
        assert!(heading_repeats_title("社交媒体已死", "Gary Vaynerchuk：社交媒体已死"));
        assert!(heading_repeats_title(
            "RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！",
            "新智元：RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！"
        ));
        assert!(!heading_repeats_title("中文摘要", "Long Live Anna's Archive"));
        assert!(!heading_repeats_title("正文", "某文：正文"));
        assert!(!heading_repeats_title("Long Live Anna's Archive extra words", "Long Live Anna's Archive"));
        let mut titled = parse_html("<h1>Long Live Anna's Archive：声援被关停的影子图书馆</h1><h2>中文摘要</h2><p>正文</p>");
        strip_duplicate_title(&mut titled, "Long Live Anna's Archive");
        assert!(matches!(titled.blocks.first(), Some(HtmlBlock::Heading { text, .. }) if text == "中文摘要"));
        let opened = strip_opening_restated_headings(
            "# RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！\n\n> 说明：这是公众号报道，全文可见。\n\n## 正文\n\n封面\n",
            "新智元：RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！",
        );
        assert!(opened.trim_start().starts_with("> 说明："), "{opened}");
        assert!(!opened.contains("RSA加密危险了"), "{opened}");
        let after_chrome = strip_opening_extract_chrome(
            opened.split_once("> 说明：这是公众号报道，全文可见。").map(|(_, rest)| rest).unwrap_or(&opened),
            "新智元：RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！",
        );
        assert!(!after_chrome.contains("## 正文"), "{after_chrome}");
        assert!(!after_chrome.contains("封面"), "{after_chrome}");
        let summary_chrome = strip_reader_chrome(
            "## 中文摘要\n\n摘要正文。\n\n*完整英文原文见「原网页」标签。*\n\nHere's the full workflow:\n\n![视频封面](img:cover)\n\n*（含视频，请在原帖观看）*\n",
        );
        assert!(summary_chrome.contains("摘要正文"), "{summary_chrome}");
        assert!(summary_chrome.contains("Here's the full workflow"), "{summary_chrome}");
        assert!(!summary_chrome.contains("原网页"), "{summary_chrome}");
        assert!(summary_chrome.contains("视频封面"), "{summary_chrome}");
        assert!(!summary_chrome.contains("请在原帖观看"), "{summary_chrome}");
        let opened_summary = strip_opening_restated_headings("## 中文摘要\n\n摘要正文从这里开始。\n", "Long Live Anna's Archive");
        assert!(opened_summary.trim_start().starts_with("摘要正文从这里开始"), "{opened_summary}");
        let chrome = strip_opening_extract_chrome(
            "## 正文\n\n![封面](img:cover)\n\n新智元报道\n\n互联网加密要变天了？\n",
            "新智元：RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！",
        );
        assert!(chrome.trim_start().starts_with("互联网加密要变天了？"), "{chrome}");
        assert!(!chrome.contains("新智元报道"), "{chrome}");
        assert!(!chrome.contains("封面"), "{chrome}");
        let note_title = strip_opening_extract_chrome(
            "社交媒体已死\nGary Vaynerchuk是美国知名连续创业者。\n",
            "Gary Vaynerchuk：社交媒体已死",
        );
        assert!(note_title.starts_with("Gary Vaynerchuk是美国知名连续创业者。"), "{note_title}");
        let after_section = strip_opening_extract_chrome(
            "---\n\n## 一、小红书笔记正文（《社交媒体已死》，账号「硅谷大脑 成长计划」）\n\n社交媒体已死\nGary Vaynerchuk是美国知名连续创业者。\n",
            "Gary Vaynerchuk：社交媒体已死",
        );
        assert!(after_section.contains("一、小红书笔记正文"), "{after_section}");
        assert!(!after_section.lines().any(|line| line.trim() == "社交媒体已死"), "{after_section}");
        assert!(after_section.contains("Gary Vaynerchuk是美国知名连续创业者。"), "{after_section}");
        let rewritten = strip_opening_restated_headings(
            "# 新智元：RSA 并未被确认攻破——Aaronson 博客与 AI 数学进展属实\n\n## 核验结论\n\n部分属实。\n",
            "新智元：RSA加密危险了？计算机大佬爆料：O/A在密码学领域取得重大突破！",
        );
        assert!(rewritten.trim_start().starts_with("## 核验结论"), "{rewritten}");
        let after_note = strip_opening_restated_headings(
            "## 一、小红书笔记正文\n\n## 社交媒体已死\n\n正文从这里开始。\n",
            "Gary Vaynerchuk：社交媒体已死",
        );
        assert!(after_note.contains("一、小红书笔记正文"), "{after_note}");
        assert!(!after_note.contains("## 社交媒体已死"), "{after_note}");
        assert!(after_note.contains("正文从这里开始"), "{after_note}");
        let (note, rest) = split_lead_editor_note("> 说明：小红书笔记说这是前天的演讲。\n> 中文全文翻译另存。\n\n## 核心观点\n\n正文\n").unwrap();
        assert!(note.contains("说明：小红书笔记"), "{note}");
        assert!(rest.starts_with("## 核心观点"), "{rest}");
        assert!(split_lead_editor_note("> 普通引用\n\n正文\n").is_none());
        let listed = note_editor_paragraphs(&html_to_markdown(
            "<p>说明：</p><ol><li>第一条说明，写得很长，用来确认列表说明也会被收进同一段笔记。</li><li>第二条说明。</li></ol><hr /><h2>正文</h2><p>正文仍是正文。</p>",
        ));
        let (note, rest) = split_lead_editor_note(&listed).unwrap();
        assert!(note.contains("第一条说明"), "{note}\n---\n{listed}");
        assert!(note.contains("第二条说明"), "{note}");
        assert!(rest.contains("正文仍是正文"), "{rest}\n---\n{listed}");
        assert!(!rest.contains("第一条说明"), "{rest}");
        let wrapped = soft_wrap_source("https://x.com/eladgil/status/21338697537341292596 (2026-12-17 14:55 太平间)");
        assert!(wrapped.contains('\u{200b}'));
        assert!(wrapped.contains("太平间"));
        assert!(!wrapped.contains("太\u{200b}平"));
        let plain: String = wrapped.chars().filter(|c| *c != '\u{200b}').collect();
        assert_eq!(plain, "https://x.com/eladgil/status/21338697537341292596 (2026-12-17 14:55 太平间)");
    }
}
