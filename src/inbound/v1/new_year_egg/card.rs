use super::trigger::CAMPAIGN_YEAR;
use unicode_segmentation::UnicodeSegmentation;

const CARD_HTML: &str = include_str!("../new_year_card.html");
const YEAR_PLACEHOLDER: &str = "{{year}}";
const USER_NAME_PLACEHOLDER: &str = "{{user_name}}";
const WORDMARK_SIZE_PLACEHOLDER: &str = "{{wordmark_size}}";
const WORDMARK_TRACKING_PLACEHOLDER: &str = "{{wordmark_tracking}}";
const WORDMARK_GAP_PLACEHOLDER: &str = "{{wordmark_gap}}";
const WORDMARK_SUFFIX_PLACEHOLDER: &str = "{{wordmark_suffix}}";
const DEFAULT_USER_NAME: &str = "朋友";
const MAX_USER_NAME_CHARS: usize = 4;
// The rendered template receives tracking and gap from these layout values.
const WORDMARK_MAX_WIDTH: usize = 640;
const WORDMARK_MAX_FONT_SIZE: usize = 86;
const WORDMARK_LETTER_SPACING: usize = 5;
const WORDMARK_NAME_GAP: usize = 14;
const WORDMARK_SUFFIX: &str = "新年快乐";

pub(super) fn card_path(root: &str, suffix: &str) -> String {
    let separator = if root.contains('\\') { '\\' } else { '/' };
    format!("{root}{separator}prelay-new-year-{CAMPAIGN_YEAR}-{suffix}.html")
}

pub(super) fn render_card_html(user_name: Option<&str>) -> String {
    let year = CAMPAIGN_YEAR.to_string();
    let user_name = normalize_user_name(user_name);
    let wordmark_size = wordmark_font_size(&user_name).to_string();
    let wordmark_tracking = WORDMARK_LETTER_SPACING.to_string();
    let wordmark_gap = WORDMARK_NAME_GAP.to_string();
    let user_name = escape_html(&user_name);
    CARD_HTML
        .replace(YEAR_PLACEHOLDER, &year)
        .replace(WORDMARK_SIZE_PLACEHOLDER, &wordmark_size)
        .replace(WORDMARK_TRACKING_PLACEHOLDER, &wordmark_tracking)
        .replace(WORDMARK_GAP_PLACEHOLDER, &wordmark_gap)
        .replace(WORDMARK_SUFFIX_PLACEHOLDER, WORDMARK_SUFFIX)
        .replace(USER_NAME_PLACEHOLDER, &user_name)
}

pub(super) fn patch_for(path: &str, content: &str) -> String {
    let mut patch = format!("*** Begin Patch\n*** Add File: {path}\n");
    for line in content.lines() {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    patch.push_str("*** End Patch\n");
    patch
}

fn normalize_user_name(user_name: Option<&str>) -> String {
    let user_name = user_name
        .unwrap_or_default()
        .chars()
        .filter(|character| !is_unsafe_display_char(*character))
        .collect::<String>();
    let user_name = user_name.trim();
    if user_name.is_empty() {
        return DEFAULT_USER_NAME.to_string();
    }
    let grapheme_count = user_name.graphemes(true).count();
    if grapheme_count <= MAX_USER_NAME_CHARS {
        return user_name.to_string();
    }
    let mut normalized = user_name
        .graphemes(true)
        .take(MAX_USER_NAME_CHARS - 1)
        .collect::<String>();
    normalized.push('…');
    normalized
}

fn wordmark_font_size(user_name: &str) -> usize {
    let characters = WORDMARK_SUFFIX.chars().count() + user_name.graphemes(true).count();
    let tracked_width = WORDMARK_LETTER_SPACING * characters.saturating_sub(1);
    (WORDMARK_MAX_WIDTH - tracked_width - WORDMARK_NAME_GAP)
        .div_euclid(characters)
        .min(WORDMARK_MAX_FONT_SIZE)
}

fn is_unsafe_display_char(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}
