use daily_feed::html::{heading_offsets, heading_offsets_with_images, parse_html, reader_font_px};
use daily_feed::verify::verify_corpus;
use std::path::Path;

#[test]
fn toc_offsets_scale_with_font_and_image_height() {
    let doc = parse_html(
        "<h2 id=\"one\">第一节</h2><p>这是一段用来拉开标题距离的中文正文，夹着 English words。</p><p><img data-k=\"pic\" alt=\"图\"></p><h2 id=\"two\">第二节</h2>",
    );
    let small = heading_offsets(&doc, reader_font_px(0), 100.0);
    let large = heading_offsets(&doc, reader_font_px(3), 100.0);
    assert_eq!(small.len(), 2);
    assert!(small[1].y > small[0].y);
    assert!(large[1].y > small[1].y);
    let tall = heading_offsets_with_images(&doc, 16.0, 100.0, |_| Some((740.0, 400.0)));
    let short = heading_offsets_with_images(&doc, 16.0, 100.0, |_| Some((740.0, 80.0)));
    assert!(tall[1].y > short[1].y);
}

#[test]
fn verify_corpus_cli_fixture_reports_coverage() {
    let report = verify_corpus(Path::new("tests/fixtures/corpus")).unwrap();
    let text = report.render();
    assert!(text.contains("items_ok="));
    assert!(text.contains("people_ok="));
    assert!(report.items_ok >= 2);
    assert!(report.avg_text_preservation_pct >= 90.0);
}
