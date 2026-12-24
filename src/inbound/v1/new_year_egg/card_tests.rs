use super::card::render_card_html;
use unicode_segmentation::UnicodeSegmentation;

#[test]
fn card_template_replaces_year_and_user_name() {
    let card = render_card_html(Some(" 小明 "));

    assert!(card.contains("<title id=\"ny-title\">2027 小明 新年快乐</title>"));
    assert!(card.contains("font-size=\"86\""));
    assert!(card.contains("letter-spacing=\"5\""));
    assert!(card.contains(">小明<tspan dx=\"14\">新年快乐</tspan></text>"));
    assert!(!card.contains("ny-personal"));
    assert!(!card.contains("祝小明"));
    assert!(!card.contains("小明，"));
    assert!(!card.contains("{{year}}"));
    assert!(!card.contains("{{user_name}}"));
    assert!(!card.contains("{{wordmark_size}}"));
    assert!(!card.contains("{{wordmark_tracking}}"));
    assert!(!card.contains("{{wordmark_gap}}"));
    assert!(!card.contains("{{wordmark_suffix}}"));
}

#[test]
fn card_template_escapes_the_display_name() {
    let card = render_card_html(Some("<x>\""));

    assert!(!card.contains("<x>"));
    assert!(card.contains("&lt;x&gt;&quot;"));
}

#[test]
fn card_template_uses_a_generic_name_when_display_name_is_missing() {
    let card = render_card_html(None);

    assert!(card.contains(">朋友<tspan dx=\"14\">新年快乐</tspan></text>"));
}

#[test]
fn card_template_scales_a_four_character_name_without_truncating_it() {
    let card = render_card_html(Some("欧阳小明"));

    assert!(card.contains("font-size=\"73\""));
    assert!(card.contains(">欧阳小明<tspan dx=\"14\">新年快乐</tspan></text>"));
}

#[test]
fn card_template_truncates_names_after_four_characters() {
    let card = render_card_html(Some("一二三四五"));

    assert!(card.contains("font-size=\"73\""));
    assert!(card.contains(">一二三…<tspan dx=\"14\">新年快乐</tspan></text>"));
    assert!(!card.contains("一二三四五"));
}

#[test]
fn card_template_keeps_combining_sequences_and_strips_controls() {
    let combining = "e\u{301}e\u{301}e\u{301}e\u{301}";
    let card = render_card_html(Some(combining));
    assert!(card.contains("font-size=\"73\""));
    assert!(card.contains(&format!(">{combining}<tspan")));

    let controlled = render_card_html(Some("小\n明\u{202e}"));
    assert!(controlled.contains(">小明<tspan dx=\"14\">新年快乐</tspan></text>"));
}

#[test]
fn card_template_uses_extended_grapheme_clusters() {
    let name = ["👨‍👩‍👧‍👦", "🇨🇳", "\u{1100}\u{1161}", "कि"].concat();
    assert_eq!(name.graphemes(true).count(), 4);

    let card = render_card_html(Some(&name));
    assert!(card.contains("font-size=\"73\""));
    assert!(card.contains(&format!(">{name}<tspan")));
}
