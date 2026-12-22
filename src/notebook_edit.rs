//! Notebook cell input reuses the native editor's buffer operations, snippet
//! expansion and completion ranking. Typing never contacts a Python kernel.
use super::*;
use crate::{buffer::Buffer, lsp::completion::quality, snippet::Session};
use egui::text::{CCursor, CCursorRange};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct TypeOptions {
    pub tab_size: usize,
    pub spaces: bool,
    pub suggest: bool,
}
impl TypeOptions {
    pub fn from(doc: &Doc, app: &App) -> Self {
        Self {
            spaces: doc.b.spaces,
            tab_size: doc.b.tab_size.clamp(1, 16),
            suggest: app
                .prefs
                .languages
                .rules(doc)
                .and_then(|r| r.quick_suggestions)
                .unwrap_or(app.prefs.suggest),
        }
    }
}
#[derive(Clone, Debug)]
struct Item {
    label: String,
    detail: String,
    insert: String,
    kind: u32,
}
pub(super) struct Popup {
    id: String,
    revision: u64,
    pub selected: usize,
    head: usize,
    prefix: usize,
    items: Vec<Item>,
}
fn ext(lang: &str) -> &str {
    match lang {
        "python" | "python3" => "py",
        "typescript" => "ts",
        "javascript" => "js",
        "rust" => "rs",
        "markdown" => "md",
        "csharp" => "cs",
        "ruby" => "rb",
        "r" => "r",
        "julia" => "jl",
        _ => lang,
    }
}
fn ident(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}
fn offset(s: &str, index: usize) -> usize {
    s.char_indices().nth(index).map_or(s.len(), |(i, _)| i)
}
fn suggestions(data: &Document, index: usize, head: usize, explicit: bool) -> Option<Popup> {
    let cell = data.cells.get(index)?;
    if cell.kind != Kind::Code {
        return None;
    }
    let lang = ext(cell.language(&data.language));
    let before = &cell.text[..offset(&cell.text, head)];
    let prefix = before
        .chars()
        .rev()
        .take_while(|c| ident(*c))
        .take(129)
        .count();
    if prefix > 128 || (!explicit && prefix < 2) {
        return None;
    }
    let line = before.rsplit('\n').next().unwrap_or("");
    if !explicit
        && (line.trim_start().starts_with(['#', '/'])
            || line.matches('"').count() % 2 == 1
            || line.matches('\'').count() % 2 == 1)
    {
        return None;
    }
    let typed = &before[offset(before, head.saturating_sub(prefix))..];
    if typed.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let folded = typed.to_lowercase();
    let mut ranked = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut add = |label: &str, detail: &str, insert: &str, kind: u32, rank: usize| {
        if label.len() > 128 || label.is_empty() || label == typed && kind != 15 {
            return;
        }
        let Some(score) = quality(&folded, label) else {
            return;
        };
        if !seen.insert((label.to_owned(), kind == 15)) {
            return;
        }
        ranked.insert(
            (score, rank, label.to_lowercase()),
            Item {
                label: label.into(),
                detail: detail.into(),
                insert: insert.into(),
                kind,
            },
        );
    };
    for keyword in crate::intelligence::keywords(lang).split_whitespace() {
        add(keyword, "keyword", keyword, 14, 2);
    }
    if lang == "py" {
        for name in "abs all any bool bytes callable chr classmethod dict dir enumerate filter float format getattr hasattr help int isinstance issubclass iter len list map max min next open ord pow print property range repr reversed round set slice sorted staticmethod str sum super tuple type zip".split_whitespace(){
            add(name,"built-in",name,3,1);
        }
    }
    for (name, detail, insert) in crate::snippet::suggestions(lang, typed)
        .into_iter()
        .take(36)
    {
        add(&name, &detail, &insert, 15, 3);
    }
    let mut remaining = 96 * 1024usize;
    for c in data
        .cells
        .iter()
        .take(index + 1)
        .rev()
        .chain(data.cells.iter().skip(index + 1))
    {
        if c.kind != Kind::Code || ext(c.language(&data.language)) != lang {
            continue;
        }
        if remaining == 0 {
            break;
        }
        let start = if c.id == cell.id {
            offset(&c.text, head).saturating_sub(remaining / 2)
        } else {
            0
        };
        let start = c.text.floor_char_boundary(start);
        let source = &c.text[start
            ..c.text
                .floor_char_boundary((start + remaining).min(c.text.len()))];
        remaining -= source.len();
        for candidate in source
            .split(|c| !ident(c))
            .filter(|v| v.len() > 1 && !v.starts_with(|c: char| c.is_ascii_digit()))
            .take(2048)
        {
            add(candidate, "notebook", candidate, 6, 0);
        }
    }
    if ranked.is_empty() {
        return None;
    }
    Some(Popup {
        id: cell.id.clone(),
        revision: cell.revision,
        selected: 0,
        head,
        prefix,
        items: ranked.into_values().take(60).collect(),
    })
}
impl Book {
    pub fn complete(&mut self, explicit: bool) {
        self.completions = self
            .data
            .cells
            .get(self.selected)
            .and_then(|c| self.cache.cursor.get(&c.id).copied())
            .and_then(|head| suggestions(&self.data, self.selected, head, explicit));
    }
    fn transform(
        &mut self,
        ctx: &Context,
        id: Id,
        opts: TypeOptions,
        edit: impl FnOnce(&mut Buffer, &str),
    ) {
        let Some(cell) = self.data.cells.get_mut(self.selected) else {
            return;
        };
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        let cursor = state.cursor.char_range().unwrap_or_default();
        let mut buf = Buffer::new(&cell.text);
        buf.tab_size = opts.tab_size;
        buf.spaces = opts.spaces;
        buf.set_cursor(cursor.secondary.index, false);
        buf.set_cursor(cursor.primary.index, true);
        edit(&mut buf, ext(cell.language(&self.data.language)));
        let next = buf.primary();
        let source = buf.text();
        if cell.text != source {
            cell.text = source;
            cell.edited();
            self.cache.markdown.remove(&cell.id);
        }
        self.cache.cursor.insert(cell.id.clone(), next.head);
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(next.anchor),
            CCursor::new(next.head),
        )));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }
    fn accept_completion(&mut self, ctx: &Context, id: Id, opts: TypeOptions) {
        if let Some(menu) = self.completions.take()
            && let Some(s) = menu.items.get(menu.selected)
        {
            self.transform(ctx, id, opts, |buf, lang| {
                let c = buf.primary();
                if c.head != menu.head || !c.is_empty() {
                    return;
                }
                buf.set_cursor(menu.head - menu.prefix, false);
                buf.set_cursor(menu.head, true);
                if s.kind == 15 {
                    Session::insert_exact(buf, &s.insert, &format!("cell.{lang}"));
                } else {
                    buf.insert(&s.insert);
                }
            });
        }
    }
    pub fn edit_key(
        &mut self,
        ctx: &Context,
        id: Id,
        key: Key,
        mods: Modifiers,
        opts: TypeOptions,
    ) -> bool {
        if self.flight.is_some() {
            return false;
        }
        if let Some(menu) = self.completions.as_mut()
            && mods.is_none()
        {
            match key {
                Key::ArrowUp => {
                    menu.selected = (menu.selected + menu.items.len() - 1) % menu.items.len();
                    return true;
                }
                Key::ArrowDown => {
                    menu.selected = (menu.selected + 1) % menu.items.len();
                    return true;
                }
                Key::Escape => {
                    self.completions = None;
                    return true;
                }
                Key::Enter | Key::Tab => {
                    self.accept_completion(ctx, id, opts);
                    return true;
                }
                Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End => {
                    self.completions = None;
                }
                _ => {}
            }
        }
        if key == Key::Space && (mods.command || mods.ctrl) {
            self.complete(true);
            return true;
        }
        let Some(cell) = self.data.cells.get(self.selected) else {
            return false;
        };
        if cell.kind != Kind::Code {
            return false;
        }
        match key {
            Key::Enter if mods.is_none() => {
                self.transform(ctx, id, opts, |b, lang| {
                    let c = b.primary();
                    let py = lang == "py" && c.start() > 0 && b.rope.char(c.start() - 1) == ':';
                    b.newline();
                    if py {
                        b.indent(false);
                    }
                });
            }
            Key::Tab if !mods.alt && !mods.command && !mods.ctrl => {
                self.transform(ctx, id, opts, |b, _| b.indent(mods.shift));
            }
            Key::Slash if mods.command && !mods.alt && !mods.shift => {
                self.transform(ctx, id, opts, |b, lang| {
                    b.toggle_comment(match lang {
                        "py" | "jl" | "r" | "rb" | "sh" => "#",
                        "sql" | "lua" => "--",
                        _ => "//",
                    })
                });
            }
            _ => return false,
        }
        true
    }
    pub fn suggestions_ui(&mut self, ctx: &Context, path: &Path, right: bool, opts: TypeOptions) {
        let Some(menu) = self.completions.as_mut() else {
            return;
        };
        let Some(cell) = self.data.cells.get(self.selected) else {
            self.completions = None;
            return;
        };
        let id = view::cell_input(path, &cell.id, right);
        if !self.editing
            || self.flight.is_some()
            || cell.id != menu.id
            || cell.revision != menu.revision
            || self.cache.cursor.get(&cell.id) != Some(&menu.head)
        {
            self.completions = None;
            return;
        }
        let Some(caret) = self.cache.caret.get(&cell.id).copied() else {
            return;
        };
        let screen = ctx.content_rect();
        let width = (screen.width() - 18.).clamp(150., 320.);
        let height = menu.items.len().min(7) as f32 * 22. + 6.;
        let pos = pos2(
            caret.left().min(screen.right() - width - 8.).max(4.),
            if caret.bottom() + height > screen.bottom() - 20. {
                caret.top() - height - 2.
            } else {
                caret.bottom() + 2.
            },
        );
        let mut clicked = None;
        let area = Area::new(id.with("notebook-completion"))
            .fixed_pos(pos)
            .movable(false)
            .order(Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(colors().menu)
                    .stroke(Stroke::new(1f32, colors().input_edge))
                    .corner_radius(4)
                    .inner_margin(Margin::same(2))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let start = menu.selected.saturating_sub(6);
                        for (i, s) in menu.items.iter().enumerate().skip(start).take(7) {
                            let (r, response) =
                                ui.allocate_exact_size(vec2(width, 22.), Sense::click());
                            let p = ui.painter_at(r);
                            if i == menu.selected || response.hovered() {
                                p.rect_filled(
                                    r,
                                    2,
                                    if i == menu.selected {
                                        colors().list_selected
                                    } else {
                                        colors().hover
                                    },
                                );
                            }
                            let (icon, fg) = symbol(s.kind);
                            let y = r.center().y;
                            p.text(
                                pos2(r.left() + 11., y),
                                Align2::CENTER_CENTER,
                                icon,
                                FontId::proportional(16.),
                                fg,
                            );
                            let label = p.text(
                                pos2(r.left() + 25., y),
                                Align2::LEFT_CENTER,
                                &s.label,
                                FontId::monospace(13.),
                                colors().editor_fg,
                            );
                            let detail = p.layout_no_wrap(
                                s.detail.clone(),
                                FontId::proportional(12.),
                                colors().dim,
                            );
                            if r.right() - detail.size().x > label.right() + 18. {
                                p.galley(
                                    pos2(
                                        r.right() - 7. - detail.size().x,
                                        y - detail.size().y * 0.5,
                                    ),
                                    detail,
                                    colors().dim,
                                );
                            }
                            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                clicked = Some(i);
                            }
                        }
                    });
            });
        if let Some(i) = clicked {
            menu.selected = i;
            self.accept_completion(ctx, id, opts);
        } else if !ctx.memory(|m| m.has_focus(id)) && !area.response.contains_pointer() {
            self.completions = None;
        }
    }
}
