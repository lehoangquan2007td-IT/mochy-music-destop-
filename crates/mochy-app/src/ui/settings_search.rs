//! Settings search (port of Android a989981d "settings search": the search
//! box on top of the settings screen that filters what is listed).
//!
//! Android keeps a hand-written index of every row. The desktop settings are
//! spread over many modules (and other parts of the app keep adding groups),
//! so instead each group is matched against **the text it actually draws**:
//! when a query is typed, a group whose title doesn't match is drawn once in
//! place, its painted text is read back from egui's paint list, and the group
//! is kept or erased (without taking space). Matching ignores case and
//! Vietnamese diacritics and also tries the other language of every string
//! (search "lyrics" with the UI in Vietnamese, or "lời" in English).
//!
//! Hooks:
//! * [`group`] — the standard settings group (title + card). The local
//!   `group()` helpers of the settings modules delegate to it, so new groups
//!   are searchable automatically.
//! * [`section`] — wraps any block that draws its own title / card (one line
//!   in `pages/settings.rs`).
//! * [`search_box`] — the box itself (top of the settings page).
//!
//! Decisions are cached per query (each group is probed once per query), so
//! a still query costs nothing more than drawing the matching groups.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Id, Rect, RichText, Shape, Ui, UiBuilder, vec2};

use crate::ui::i18n::{other_language, tr};
use crate::widgets::{self, TEXT, TEXT_DIM};

#[derive(Clone, Default)]
struct SearchState {
    query: String,
    /// Folded words of `query`.
    words: Arc<Vec<String>>,
    /// Group key → shown, for the current query.
    decided: HashMap<String, bool>,
    /// Groups shown this pass / last pass (for the "no results" line).
    shown_now: usize,
    shown_last: usize,
    /// Inside a probed or title-matched block: nested groups draw as is.
    passthrough: u32,
}

fn state_id() -> Id {
    Id::unique("mochy_settings_search")
}

fn with_state<R>(ui: &Ui, f: impl FnOnce(&mut SearchState) -> R) -> R {
    ui.ctx().data_mut(|d| f(d.get_temp_mut_or_default::<SearchState>(state_id())))
}

/// Set the query (e.g. from a deep link); clears the cached decisions.
pub fn set_query(ctx: &egui::Context, q: &str) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<SearchState>(state_id());
        if s.query != q {
            s.query = q.to_owned();
            s.words = Arc::new(words(q));
            s.decided.clear();
        }
    });
}

/// A query is typed (the settings show search results).
pub fn active(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| !d.get_temp_mut_or_default::<SearchState>(state_id()).words.is_empty())
}

/// Groups shown so far on this pass (a page can tell whether any of its own matched).
pub fn shown_now(ctx: &egui::Context) -> usize {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<SearchState>(state_id()).shown_now)
}

/// Lower-case, Vietnamese diacritics removed (`Lời bài hát` → `loi bai hat`).
pub fn fold(s: &str) -> String {
    const GROUPS: [(&str, char); 7] = [
        ("àáạảãâầấậẩẫăằắặẳẵ", 'a'),
        ("èéẹẻẽêềếệểễ", 'e'),
        ("ìíịỉĩ", 'i'),
        ("òóọỏõôồốộổỗơờớợởỡ", 'o'),
        ("ùúụủũưừứựửữ", 'u'),
        ("ỳýỵỷỹ", 'y'),
        ("đ", 'd'),
    ];
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c)) // combining marks
        .map(|c| if c.is_ascii() { c } else { GROUPS.iter().find(|(g, _)| g.contains(c)).map(|(_, b)| *b).unwrap_or(c) })
        .collect()
}

/// The folded words of a query.
pub fn words(q: &str) -> Vec<String> {
    fold(q).split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Every query word appears in the (folded) haystack.
pub fn matches(words: &[String], folded_haystack: &str) -> bool {
    words.iter().all(|w| folded_haystack.contains(w.as_str()))
}

/// Fold `texts` plus each one's translation into one haystack.
pub fn haystack<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for t in texts {
        out.push_str(&fold(t));
        out.push('\n');
        if let Some(o) = other_language(t) {
            out.push_str(&fold(o));
            out.push('\n');
        }
    }
    out
}

/// The search box (top of the settings page). Esc clears it.
pub fn search_box(ui: &mut Ui) {
    // Screenshot mode: `MOCHY_SHOTS_SETTINGS_QUERY=<text>` types a query once.
    static SHOT_QUERY: std::sync::Once = std::sync::Once::new();
    SHOT_QUERY.call_once(|| {
        if std::env::var_os("MOCHY_SHOTS").is_some()
            && let Ok(q) = std::env::var("MOCHY_SHOTS_SETTINGS_QUERY")
        {
            set_query(ui.ctx(), &q);
        }
    });
    let (mut q, shown_last) = with_state(ui, |s| {
        s.shown_last = s.shown_now;
        s.shown_now = 0;
        (s.query.clone(), s.shown_last)
    });
    ui.horizontal(|ui| {
        // The edit adds its 2×10 px margin around this width.
        let room = 20.0 + if q.is_empty() { 0.0 } else { 36.0 };
        let edit = egui::TextEdit::singleline(&mut q)
            .hint_text(tr("Search settings"))
            // Leave room for the clear button so the row never widens its column.
            .desired_width((ui.available_width() - room).clamp(80.0, 420.0))
            .margin(vec2(10.0, 6.0));
        let r = ui.add(edit);
        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            q.clear();
        }
        if !q.is_empty() && ui.small_button("✕").on_hover_text(tr("Clear")).clicked() {
            q.clear();
        }
    });
    set_query(ui.ctx(), &q);
    if !q.trim().is_empty() && shown_last == 0 {
        ui.add_space(8.0);
        ui.label(RichText::new(format!("{} “{}”", tr("No settings match"), q.trim())).color(TEXT_DIM));
    }
}

/// The standard settings group: a title over a card. Filtered by the search.
pub fn group(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    filtered(ui, title, &[title], |ui| draw_group(ui, title, body));
}

/// [`group`] with extra search words that aren't drawn (synonyms).
#[allow(dead_code)]
pub fn group_with_keywords(ui: &mut Ui, title: &str, keywords: &str, body: impl FnOnce(&mut Ui)) {
    filtered(ui, title, &[title, keywords], |ui| draw_group(ui, title, body));
}

/// Filter a block that draws its own title / card (`key` must be unique on
/// the settings page; `keywords` are extra search words).
pub fn section(ui: &mut Ui, key: &str, keywords: &str, body: impl FnOnce(&mut Ui)) {
    filtered(ui, key, &[keywords], body);
}

fn draw_group(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(crate::ui::theme::subheading(ui.ctx(), 18.0)).strong().color(TEXT));
    ui.add_space(6.0);
    let r = crate::ui::looks::card_frame(widgets::SURFACE, 14).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        body(ui);
    });
    crate::ui::looks::card_finish(ui, r.response.rect, 14.0);
}

fn passthrough<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    with_state(ui, |s| s.passthrough += 1);
    let r = body(ui);
    with_state(ui, |s| s.passthrough = s.passthrough.saturating_sub(1));
    r
}

fn filtered(ui: &mut Ui, key: &str, labels: &[&str], body: impl FnOnce(&mut Ui)) {
    let (words, nested, decided) = with_state(ui, |s| (Arc::clone(&s.words), s.passthrough > 0, s.decided.get(key).copied()));
    if words.is_empty() || nested {
        body(ui);
        return;
    }
    if matches(&words, &haystack(labels.iter().copied())) {
        with_state(ui, |s| s.shown_now += 1);
        passthrough(ui, body);
        return;
    }
    match decided {
        Some(true) => {
            with_state(ui, |s| s.shown_now += 1);
            body(ui);
        }
        Some(false) => {}
        None if ui.ctx().will_discard() => {}
        None => {
            let shown = probe(ui, &words, body);
            with_state(ui, |s| {
                s.decided.insert(key.to_owned(), shown);
                if shown {
                    s.shown_now += 1;
                }
            });
        }
    }
}

/// Draw `body` in place without taking space, read back its text, then keep
/// it (taking its space) when it matches or erase it when it doesn't.
fn probe(ui: &mut Ui, words: &[String], body: impl FnOnce(&mut Ui)) -> bool {
    let layer = ui.layer_id();
    let parent_clip = ui.clip_rect();
    let avail = ui.available_rect_before_wrap();
    let max = Rect::from_min_size(avail.min, vec2(avail.width(), avail.height().min(1.0e6)));
    let start = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
    let mut child = ui.new_child(UiBuilder::new().max_rect(max).layout(*ui.layout()).id_salt("settings_search_probe"));
    // Everything paints (also below the fold), so all of its text is seen.
    child.set_clip_rect(Rect::from_min_size(max.min, vec2(max.width().max(1.0), 1.0e6)));
    passthrough(&mut child, body);
    let used = child.min_rect();

    let texts: Vec<String> = ui.ctx().graphics(|g| {
        let mut v = Vec::new();
        if let Some(list) = g.get(layer) {
            for cs in list.all_entries().skip(start) {
                collect_text(&cs.shape, &mut v);
            }
        }
        v
    });
    let shown = matches(words, &haystack(texts.iter().map(String::as_str)));
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx().0;
        for i in start..end {
            let idx = egui::layers::ShapeIdx(i);
            if shown {
                list.mutate_shape(idx, |cs| cs.clip_rect = cs.clip_rect.intersect(parent_clip));
            } else {
                list.reset_shape(idx);
            }
        }
    });
    if shown {
        ui.advance_cursor_after_rect(used);
    }
    ui.ctx().request_repaint();
    shown
}

fn collect_text(shape: &Shape, out: &mut Vec<String>) {
    match shape {
        Shape::Text(t) => {
            let s = t.galley.text();
            if !s.trim().is_empty() {
                out.push(s.to_owned());
            }
        }
        Shape::Vec(v) => v.iter().for_each(|s| collect_text(s, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_ignores_case_and_vietnamese_marks() {
        assert_eq!(fold("Lời bài hát"), "loi bai hat");
        assert_eq!(fold("ĐỒNG BỘ"), "dong bo");
        assert_eq!(fold("Âm lượng"), "am luong");
        // Decomposed input (base letter + combining mark) folds the same.
        assert_eq!(fold("a\u{301}m"), "am");
        assert_eq!(words("  Phông  chữ, BOLD "), vec!["phong", "chu", "bold"]);
    }

    #[test]
    fn every_word_must_match() {
        let hay = haystack(["Cover corner radius", "Pure black background"]);
        assert!(matches(&words("corner"), &hay));
        assert!(matches(&words("black cover"), &hay));
        assert!(!matches(&words("black lyrics"), &hay));
        assert!(matches(&words(""), &hay));
    }

    #[test]
    fn matches_the_other_language_too() {
        // Settings is "Cài đặt"; either language finds it in either UI.
        let en = haystack(["Settings"]);
        assert!(matches(&words("cai dat"), &en));
        let vi = haystack(["Cài đặt"]);
        assert!(matches(&words("settings"), &vi));
        assert!(matches(&words("cài"), &vi));
    }

    #[test]
    fn groups_filter_by_drawn_text() {
        let ctx = egui::Context::default();
        let mut shown: Vec<&str> = Vec::new();
        let run = |q: &str, shown: &mut Vec<&'static str>| {
            set_query(&ctx, q);
            for _ in 0..2 {
                shown.clear();
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    group(ui, "Playback", |ui| {
                        ui.label("Normalize volume");
                        shown.push("Playback");
                    });
                    group(ui, "Appearance", |ui| {
                        ui.label("Pure black background");
                        shown.push("Appearance");
                    });
                    section(ui, "storage", "cache folder", |ui| {
                        ui.label("Storage");
                        shown.push("Storage");
                    });
                });
                out.textures_delta.clear();
            }
        };
        run("", &mut shown);
        assert_eq!(shown, ["Playback", "Appearance", "Storage"]);
        // Matched by a row label (second pass uses the cached decision).
        run("black", &mut shown);
        assert_eq!(shown, ["Appearance"]);
        // Matched by a title, by a keyword, and nothing.
        run("playback", &mut shown);
        assert_eq!(shown, ["Playback"]);
        run("cache", &mut shown);
        assert_eq!(shown, ["Storage"]);
        run("zzz", &mut shown);
        assert!(shown.is_empty());
    }
}
