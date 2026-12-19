use crate::model::{parse_feed, parse_topics_doc, Item, ReadRec, Topic};

pub fn items() -> Vec<Item> {
    let mut items = parse_feed(include_str!("../fixtures/sample_items.json"))
        .map(|f| f.items)
        .unwrap_or_default();
    let extras = [
        ("c1demo0001", "2026-12-18", "社区保种看板开始标注濒危种子", "保种观察", "监测", "开源看板按种子健康度列出磁力链接，方便志愿者优先做种。数字来自公开目录，未经独立复核。"),
        ("c1demo0002", "2026-12-17", "OpenDesign TV 把短剧模板放进开源仓库", "影视手记", "动态", "作者称工作台可被多种 Agent 直接操作。播放量和成本数字均为作者自述。"),
        ("c1demo0003", "2026-12-16", "影子图书馆公告称项目可能就此结束", "档案通讯", "动态", "公告说团队无法再访问服务器，志愿成员无恙，并请社区自行保存已公开的目录。"),
        ("c1demo0004", "2026-12-15", "一篇讲清楚本地优先阅读器为什么要先显示缓存", "编辑部", "方法", "启动时先读本地库，网络恢复后再增量同步。已读状态按时间戳合并，避免旧设备覆盖新记录。"),
        ("c1demo0005", "2026-12-14", "表格、公式和代码块也可以离线排版", "编辑部", "方法", "阅读页用原生 Markdown 渲染标题、列表、表格、公式和代码，外链交给系统浏览器。"),
        ("c1demo0006", "2026-12-12", "把最近三十篇和书签预先放到磁盘", "编辑部", "方法", "预缓存会拉取摘要、原文译文和配图，断网后仍能打开这些文章。"),
    ];
    for (id, date, title, source, category, takeaway) in extras {
        items.push(Item {
            id: id.into(),
            date: date.into(),
            title: title.into(),
            author: source.into(),
            source: source.into(),
            category: category.into(),
            takeaway: takeaway.into(),
            url: format!("https://example.test/{id}"),
            wiki_url: String::new(),
            image: String::new(),
            image_kind: "cover".into(),
            image_source: String::new(),
            poster: String::new(),
            kind: "article".into(),
            scope: "shared".into(),
            access: "open".into(),
            restricted: false,
            themes: vec!["offline".into()],
            tags: vec![],
            topic_ids: vec![],
            raw: "{}".into(),
            ..Item::default()
        });
    }
    items
}

pub fn topics() -> Vec<Topic> {
    let mut topics = parse_topics_doc(include_str!("../fixtures/sample_topics.json")).unwrap_or_default();
    if let Some(t) = topics.iter_mut().find(|t| t.id == "annas-archive-shutdown") {
        t.items = vec!["c1demo0003".into(), "c1demo0001".into()];
    }
    if let Some(t) = topics.iter_mut().find(|t| t.id == "tom-huang-ai-opendesign-") {
        t.items = vec!["c1demo0002".into(), "c1demo0005".into()];
    }
    topics
}

pub fn read_map() -> std::collections::HashMap<String, ReadRec> {
    let mut map = std::collections::HashMap::new();
    map.insert(
        "a8b2f6f851".into(),
        ReadRec {
            read: true,
            at: 1,
            how: "manual".into(),
            dirty: false,
        },
    );
    map
}

pub fn summary_markdown(item: &Item) -> String {
    format!(
        "# {title}\n\n{takeaway}\n\n这篇摘要按阅读顺序整理公开信息，方便先看结论，再决定要不要打开原文。段落保持正常行距，列表、表格和公式都留在同一栏里。\n\n## 要点\n\n- 来源：{source}\n- 日期：{date}\n- 分类：{category}\n\n| 字段 | 内容 |\n| --- | --- |\n| 作者 | {author} |\n| 类型 | {kind} |\n\n行内公式 $E = mc^2$。展示公式：

$$
a^2 + b^2 = c^2
$$

以及一段代码：\n\n```rust\nfn cached() -> bool {{ true }}\n```\n\n![示意图](demo://poster/{id})\n\n外部链接会在系统浏览器打开：[原网页]({url})\n",
        title = item.title,
        takeaway = item.takeaway,
        source = item.source,
        date = item.date,
        category = item.category,
        author = item.author,
        kind = item.kind,
        id = item.id,
        url = if item.url.is_empty() { crate::paths::DEFAULT_SERVER.into() } else { item.url.clone() },
    )
}

pub fn original_markdown(item: &Item) -> String {
    format!(
        "## 原文\n\nThis note is a local stand-in for the original article **{title}**.\n\n## 译文\n\n这是「{title}」的译文页签。离线时先显示已经缓存的正文；尚未缓存时，这里会说明需要联网后再取。\n\n> {takeaway}\n",
        title = item.title,
        takeaway = item.takeaway,
    )
}

/// 演示封面。有成图时用编辑风海报，否则退回程序绘制。
pub fn cover_png(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "ab32ee925d" => include_bytes!("../assets/covers/ab32ee925d.png"),
        "a8b2f6f851" => include_bytes!("../assets/covers/a8b2f6f851.png"),
        "8eda479beb" => include_bytes!("../assets/covers/8eda479beb.png"),
        "c1demo0001" => include_bytes!("../assets/covers/c1demo0001.png"),
        "c1demo0002" => include_bytes!("../assets/covers/c1demo0002.png"),
        "c1demo0003" => include_bytes!("../assets/covers/c1demo0003.png"),
        "c1demo0004" => include_bytes!("../assets/covers/c1demo0004.png"),
        "c1demo0005" => include_bytes!("../assets/covers/c1demo0005.png"),
        "c1demo0006" => include_bytes!("../assets/covers/c1demo0006.png"),
        "reader" => include_bytes!("../assets/covers/reader.png"),
        _ => return None,
    })
}

/// 一张不依赖解码器的编辑风封面，供无头截图和缺图时使用。
pub fn poster_rgba(seed: &str, w: u32, h: u32) -> Vec<u8> {
    let mut hash: u32 = 2166136261;
    for b in seed.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(16777619);
    }
    let palettes: [[u8; 9]; 6] = [
        [196, 92, 58, 244, 214, 176, 92, 42, 36],
        [46, 78, 92, 214, 176, 122, 232, 214, 186],
        [58, 52, 78, 196, 122, 92, 236, 220, 196],
        [122, 58, 52, 232, 196, 150, 64, 48, 42],
        [52, 84, 68, 214, 186, 132, 236, 224, 196],
        [72, 64, 52, 188, 132, 84, 240, 226, 204],
    ];
    let p = palettes[(hash as usize) % palettes.len()];
    let mut out = vec![0u8; (w * h * 4) as usize];
    let cx = (w as f32) * (0.62 + ((hash >> 3) % 18) as f32 / 100.0);
    let cy = (h as f32) * (0.38 + ((hash >> 7) % 16) as f32 / 100.0);
    let radius = (w.min(h) as f32) * 0.42;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let t = y as f32 / h.max(1) as f32;
            let mut r = p[0] as f32 * (1.0 - t) + p[3] as f32 * t;
            let mut g = p[1] as f32 * (1.0 - t) + p[4] as f32 * t;
            let mut b = p[2] as f32 * (1.0 - t) + p[5] as f32 * t;
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            if d < radius {
                let k = 1.0 - d / radius;
                r = r * (1.0 - 0.42 * k) + p[6] as f32 * 0.42 * k;
                g = g * (1.0 - 0.42 * k) + p[7] as f32 * 0.42 * k;
                b = b * (1.0 - 0.42 * k) + p[8] as f32 * 0.42 * k;
            }
            let dx2 = x as f32 - w as f32 * 0.22;
            let dy2 = y as f32 - h as f32 * 0.72;
            let d2 = (dx2 * dx2 + dy2 * dy2).sqrt();
            let r2 = (w.min(h) as f32) * 0.28;
            if d2 < r2 {
                let k = (1.0 - d2 / r2) * 0.28;
                r = r * (1.0 - k) + p[3] as f32 * k;
                g = g * (1.0 - k) + 40.0 * k;
                b = b * (1.0 - k) + p[2] as f32 * k;
            }
            if x < 8 {
                r = p[6] as f32;
                g = p[7] as f32;
                b = p[8] as f32;
            }
            let band = ((x as f32 / w.max(1) as f32) + (y as f32 / h.max(1) as f32) * 0.35
                + (hash % 7) as f32 * 0.04)
                .fract();
            if band < 0.08 {
                r = r * 0.82 + p[6] as f32 * 0.18;
                g = g * 0.82 + p[7] as f32 * 0.18;
                b = b * 0.82 + p[8] as f32 * 0.18;
            }
            if y + 10 > h {
                r = p[6] as f32;
                g = p[7] as f32;
                b = p[8] as f32;
            }
            out[i] = r.clamp(0.0, 255.0) as u8;
            out[i + 1] = g.clamp(0.0, 255.0) as u8;
            out[i + 2] = b.clamp(0.0, 255.0) as u8;
            out[i + 3] = 255;
        }
    }
    out
}
