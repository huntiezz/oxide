//! Declarative VS Code color themes. The picker previews a complete UI and
//! syntax snapshot without changing the saved setting until confirmation.
use crate::{
    App, icons, import,
    packages::Package,
    style::{self, Palette},
};
use eframe::egui::{Theme as Appearance, *};
use serde::Deserialize;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};
use syntect::highlighting::{Color, StyleModifier, Theme, ThemeItem, ThemeSet};
use zip::ZipArchive;

pub const DEFAULT: &str = "Dark 2026";

#[derive(Clone, Copy, Deserialize)]
enum Kind {
    #[serde(rename = "vs-dark")]
    Dark,
    #[serde(rename = "vs")]
    Light,
    #[serde(rename = "hc-black")]
    ContrastDark,
    #[serde(rename = "hc-light")]
    ContrastLight,
}
impl Kind {
    fn dark(self) -> bool {
        matches!(self, Self::Dark | Self::ContrastDark)
    }
    fn contrast(self) -> bool {
        matches!(self, Self::ContrastDark | Self::ContrastLight)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::ContrastDark => "Dark High Contrast",
            Self::ContrastLight => "Light High Contrast",
        }
    }
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    id: Option<String>,
    source: String,
    path: String,
    #[serde(rename = "uiTheme")]
    kind: Kind,
    #[serde(deserialize_with = "swatch")]
    preview: [Color32; 5],
    #[serde(skip)]
    compiled: OnceLock<Arc<Compiled>>,
    #[serde(skip)]
    installed: bool,
}

fn swatch<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[Color32; 5], D::Error> {
    Ok(<[String; 5]>::deserialize(d)?.map(|s| hex(&s).unwrap_or_default()))
}

static BUILTINS: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/themes/catalog.json")).expect("theme catalog")
});

type Archive = ZipArchive<Cursor<&'static [u8]>>;
static FILES: LazyLock<Archive> = LazyLock::new(|| {
    ZipArchive::new(Cursor::new(
        include_bytes!("../assets/themes/themes.zip").as_slice(),
    ))
    .expect("bundled theme files")
});

impl Entry {
    fn key(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.name)
    }

    fn load(&self) -> &Arc<Compiled> {
        // Installed entries arrive already compiled on a worker. For built-ins
        // inflate and compile the selected theme only, then reuse it.
        self.compiled.get_or_init(|| {
            let mut files = FILES.clone();
            let read = |path: &str| {
                let mut file = files.by_name(&format!("{}/{path}", self.source)).ok()?;
                let mut data = Vec::new();
                file.read_to_end(&mut data).ok()?;
                Some(data)
            };
            compile(&self.path, self.kind, read).expect("valid bundled theme")
        })
    }
}

pub(crate) struct Compiled {
    pub id: u64,
    pub colors: Palette,
    pub syntax: Theme,
    pub code: CodeColors,
    pub language: LanguageColors,
    pub semantic: Option<crate::semantic::Rules>,
}
#[derive(Clone, Copy)]
pub(crate) struct CommentColors {
    pub range: Color32,
    pub glyph: Color32,
    pub unresolved: Color32,
    pub draft: Color32,
    pub overview: Color32,
    pub overview_unresolved: Color32,
    pub overview_draft: Color32,
}
/// These surfaces have independent color tokens in VS Code themes.
/// Keep them in the compiled theme to avoid lookups while drawing rows.
#[derive(Clone, Copy)]
pub(crate) struct LanguageColors {
    pub comments: CommentColors,
    pub bg: Color32,
    pub fg: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub hover_border: Color32,
    pub hover_text: Color32,
    pub argument: Color32,
    pub list_bg: Color32,
    pub list_fg: Color32,
    pub list_border: Color32,
    pub selected: Color32,
    pub selected_fg: Color32,
    pub selected_icon: Option<Color32>,
    pub outline: Color32,
    pub highlight: Color32,
    pub focus_highlight: Color32,
    pub symbol_background: [Color32; 3],
    pub symbol_marker: [Color32; 3],
    pub symbol_mini: Color32,
    pub inlay_fg: [Color32; 3],
    pub inlay_bg: [Color32; 3],
    pub lens_fg: Color32,
    pub ghost_fg: Color32,
    pub ghost_bg: Color32,
    pub peek_bg: Color32,
    pub peek_title: Color32,
    pub peek_border: Color32,
    pub peek_match: Color32,
    pub peek_selected: Color32,
    pub list_focus: Color32,
    pub bulb: Color32,
}
pub(crate) struct CodeColors {
    pub keyword: Color32,
    pub flow: Color32,
    pub method: Color32,
    pub variable: Color32,
    pub constant: Color32,
    pub parameter: Color32,
    pub modifier: Color32,
    pub literal: Color32,
    pub number: Color32,
    pub operator: Color32,
    pub this: Color32,
    pub property: Color32,
    pub comment: Color32,
    pub string: Color32,
    pub type_name: Color32,
    pub brackets: Vec<Color32>,
}

pub(crate) fn default_theme() -> &'static Arc<Compiled> {
    BUILTINS[0].load()
}

thread_local! {
    static CURRENT: RefCell<Arc<Compiled>> = RefCell::new(default_theme().clone());
}

pub(crate) fn current() -> Arc<Compiled> {
    CURRENT.with_borrow(Arc::clone)
}

pub(crate) fn current_id() -> u64 {
    CURRENT.with_borrow(|theme| theme.id)
}

fn activate(ctx: &Context, theme: &Arc<Compiled>) {
    if current_id() != theme.id {
        CURRENT.set(theme.clone());
        ctx.request_repaint();
    }
    if style::palette() != theme.colors {
        style::apply_palette(ctx, theme.colors);
    }
}

// Parse VS Code's #RGB, #RGBA, #RRGGBB and #RRGGBBAA in sRGB space.
fn hex(s: &str) -> Option<Color32> {
    let digits = s.strip_prefix('#')?;
    if !matches!(digits.len(), 3 | 4 | 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let width = if digits.len() <= 4 { 1 } else { 2 };
    let mut rgba = [255; 4];
    for (out, chunk) in rgba.iter_mut().zip(digits.as_bytes().chunks_exact(width)) {
        let n = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
        *out = if width == 1 { n * 17 } else { n };
    }
    let [r, g, b, a] = rgba;
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
fn token(color: Color32) -> Color {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color { r, g, b, a }
}
fn ui_color(c: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

fn luminance(c: Color32) -> f32 {
    fn linear(byte: u8) -> f32 {
        let f = byte as f32 / 255.;
        if f <= 0.04045 {
            f / 12.92
        } else {
            ((f + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}
fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

// Missing foreground roles often inherit poorly when one surface (activity
// bar, status bar, quick input) uses the opposite tone to the editor.
fn readable(bg: Color32, fg: Color32) -> Color32 {
    let fg = bg.blend(fg);
    if contrast(bg, fg) >= 3.0 {
        return fg;
    }
    let target = if luminance(bg) > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    for n in 1..10 {
        let c = fg.lerp_to_gamma(target, n as f32 / 10.);
        if contrast(bg, c) >= 4.5 {
            return c;
        }
    }
    target
}

#[derive(Default)]
struct Data {
    colors: HashMap<String, Color32>,
    semantic: HashMap<String, crate::semantic::Patch>,
    semantic_enabled: Option<bool>,
    scopes: Vec<ThemeItem>,
}

impl Data {
    fn get(&self, names: &[&str], fallback: Color32) -> Color32 {
        names
            .iter()
            .find_map(|k| self.colors.get(*k).copied())
            .unwrap_or(fallback)
    }

    fn palette(&self, kind: Kind) -> Palette {
        let dark = kind.dark();
        let hc = kind.contrast();
        let pair = |d, l| rgb(if dark { d } else { l });
        let base = if hc {
            pair(0, 0xffffff)
        } else {
            pair(0x1e1e1e, 0xffffff)
        };
        let ink = if hc {
            pair(0xffffff, 0x292929)
        } else {
            pair(0xd4d4d4, 0x333333)
        };
        let get = |key: &str, fallback| self.get(&[key], fallback);
        let bg = base.blend(get("editor.background", base));
        let editor_fg = readable(bg, get("editor.foreground", ink));
        let panel = bg.blend(self.get(
            &["sideBar.background", "panel.background"],
            if hc { bg } else { pair(0x252526, 0xf3f3f3) },
        ));
        let line = panel.blend(self.get(
            &[
                "contrastBorder",
                "sideBar.border",
                "panel.border",
                "menu.border",
            ],
            if hc {
                pair(0x6fc3df, 0x0f4a85)
            } else {
                panel.lerp_to_gamma(ink, 0.12)
            },
        ));
        let text = readable(panel, self.get(&["sideBar.foreground", "foreground"], ink));
        let dim = readable(
            panel,
            get(
                "descriptionForeground",
                text.lerp_to_gamma(panel, if hc { 0.05 } else { 0.28 }),
            ),
        );
        let strong = readable(
            panel,
            get("list.activeSelectionForeground", pair(0xededed, 0x111111)),
        );
        let menu = bg.blend(self.get(
            &[
                "menu.background",
                "editorWidget.background",
                "dropdown.background",
            ],
            panel,
        ));
        let menu_fg = readable(menu, get("menu.foreground", text));
        let quick_bg = menu.blend(get("quickInput.background", menu));
        let quick_fg = readable(quick_bg, get("quickInput.foreground", menu_fg));
        let input_bg = panel.blend(get(
            "input.background",
            if hc { bg } else { pair(0x3c3c3c, 0xffffff) },
        ));
        // Workbench defaults for themes which only specify editor colors.
        let title_bg = panel.blend(get(
            "titleBar.activeBackground",
            if hc { bg } else { pair(0x3c3c3c, 0xdddddd) },
        ));
        let title_fg = readable(
            title_bg,
            get(
                "titleBar.activeForeground",
                if hc {
                    editor_fg
                } else {
                    pair(0xcccccc, 0x333333)
                },
            ),
        );
        let cmd_bg = title_bg.blend(get(
            "commandCenter.background",
            title_bg.lerp_to_gamma(title_fg, 0.05),
        ));
        let cmd_fg = readable(cmd_bg, get("commandCenter.foreground", title_fg));
        let cmd_hover = title_bg.blend(get(
            "commandCenter.activeBackground",
            title_bg.lerp_to_gamma(title_fg, 0.08),
        ));
        let activity_bg = panel.blend(get(
            "activityBar.background",
            if hc { bg } else { pair(0x333333, 0x2c2c2c) },
        ));
        let activity_fg = readable(
            activity_bg,
            get(
                "activityBar.foreground",
                if hc { editor_fg } else { Color32::WHITE },
            ),
        );
        let activity_dim = readable(
            activity_bg,
            get(
                "activityBar.inactiveForeground",
                if hc {
                    activity_fg
                } else {
                    activity_fg.gamma_multiply(0.4)
                },
            ),
        );
        let activity_active = activity_bg.blend(self.get(
            &[
                "activityBar.activeBackground",
                "modernActivityBarItem.activeBackground",
            ],
            activity_bg.lerp_to_gamma(activity_fg, 0.14),
        ));
        let activity_hover = activity_bg.blend(get(
            "modernActivityBarItem.hoverBackground",
            activity_bg.lerp_to_gamma(activity_fg, 0.08),
        ));
        let status_bg = panel.blend(get(
            "statusBar.background",
            if hc { bg } else { rgb(0x007acc) },
        ));
        let terminal_bg = bg.blend(get("terminal.background", bg));
        let active = panel.blend(self.get(
            &[
                "activityBar.activeBackground",
                "inputOption.activeBackground",
            ],
            panel.lerp_to_gamma(text, 0.14),
        ));
        let blue = panel.blend(get(
            "button.background",
            if hc {
                pair(0x0e639c, 0x0f4a85)
            } else {
                pair(0x0e639c, 0x007acc)
            },
        ));
        let button_fg = readable(blue, get("button.foreground", Color32::WHITE));
        let focus = self
            .get(
                &["focusBorder", "contrastActiveBorder"],
                pair(0x007fd4, 0x0069cc),
            )
            .to_opaque();
        let quick_selected = quick_bg.blend(self.get(
            &[
                "quickInputList.focusBackground",
                "list.activeSelectionBackground",
            ],
            blue,
        ));
        let banner = panel.blend(self.get(
            &["banner.background", "list.activeSelectionBackground"],
            if hc { panel } else { pair(0x04395e, 0x004386) },
        ));
        let tab_inactive = panel.blend(self.get(
            &[
                "editorGroupHeader.connectedTabsBackground",
                "tab.inactiveBackground",
            ],
            panel,
        ));
        let green = readable(
            panel,
            self.get(
                &[
                    "gitDecoration.addedResourceForeground",
                    "editorGutter.addedBackground",
                ],
                pair(0x73c991, 0x107c10),
            ),
        );
        let orange = readable(
            panel,
            self.get(
                &[
                    "list.warningForeground",
                    "gitDecoration.modifiedResourceForeground",
                ],
                pair(0xe5ba7d, 0x855f00),
            ),
        );
        let red = readable(
            panel,
            self.get(
                &["errorForeground", "list.errorForeground"],
                pair(0xf48771, 0xad0707),
            ),
        );
        let diff_added = bg.blend(get(
            "diffEditor.insertedLineBackground",
            green.gamma_multiply(0.16),
        ));
        let diff_removed = bg.blend(get(
            "diffEditor.removedLineBackground",
            red.gamma_multiply(0.16),
        ));

        // Some high contrast themes expect the renderer to invert selected
        // text. Keep syntax visible on our translucent editor overlays.
        let overlay = |key: &str, fallback| {
            let fill = bg.blend(get(key, fallback));
            if contrast(fill, editor_fg) < 2.5 {
                bg.lerp_to_gamma(fill, 0.33)
            } else {
                fill
            }
        };
        let select = overlay("editor.selectionBackground", pair(0x264f78, 0xadd6ff));
        Palette {
            dark,
            bg,
            panel,
            line,
            text,
            dim,
            blue,
            select,
            green,
            orange,
            red,
            menu,
            active,
            editor_fg,
            strong,
            button_fg,
            banner,
            quick_bg,
            quick_selected,
            title_bg,
            activity_bg,
            status_bg,
            input_bg,
            git_added:readable(panel,get("gitDecoration.addedResourceForeground",pair(0x81b88b,0x587c0c))),
            git_untracked:readable(panel,get("gitDecoration.untrackedResourceForeground",pair(0x73c991,0x007100))),
            git_modified:readable(panel,get("gitDecoration.modifiedResourceForeground",pair(0xe2c08d,0x895503))),
            git_deleted:readable(panel,get("gitDecoration.deletedResourceForeground",pair(0xc74e39,0xad0707))),
            git_conflict:readable(panel,get("gitDecoration.conflictingResourceForeground",pair(0xe4676b,0xad0707))),
            diff_added,
            diff_removed,
            terminal_bg,
            tab_inactive,
            focus,
            menu_fg,
            quick_fg,
            link: readable(panel, get("textLink.foreground", pair(0x3794ff, 0x006ab1))),
            surface_edge: panel
                .blend(self.get(&["surface.border", "editorGroupHeader.tabsBorder"], line)),
            input_edge: input_bg.blend(self.get(&["input.border", "dropdown.border"], line)),
            list_selected: panel.blend(get("list.inactiveSelectionBackground", active)),
            inactive_selection_fg: self.colors.get("list.inactiveSelectionForeground").copied(),
            cmd_border: title_bg.blend(get("commandCenter.border", line)),
            button_hover: {
                let hover = blue.blend(get(
                    "button.hoverBackground",
                    blue.lerp_to_gamma(button_fg, 0.08),
                ));
                if contrast(hover, button_fg) >= 3. {
                    hover
                } else {
                    blue
                }
            },
            hover: panel
                .blend(self.get(&["toolbar.hoverBackground", "list.hoverBackground"], active)),
            banner_fg: readable(
                banner,
                self.get(
                    &["banner.foreground", "list.activeSelectionForeground"],
                    Color32::WHITE,
                ),
            ),
            quick_selected_fg: readable(
                quick_selected,
                self.get(
                    &[
                        "quickInputList.focusForeground",
                        "list.activeSelectionForeground",
                    ],
                    button_fg,
                ),
            ),
            title_fg,
            cmd_bg,
            cmd_fg,
            cmd_hover,
            activity_fg,
            activity_dim,
            activity_active,
            activity_hover,
            status_fg: readable(
                status_bg,
                get(
                    "statusBar.foreground",
                    if hc { editor_fg } else { Color32::WHITE },
                ),
            ),
            tab_fg: readable(bg, get("tab.activeForeground", text)),
            tab_inactive_fg: readable(tab_inactive, get("tab.inactiveForeground", dim)),
            rule: bg.blend(get(
                "textSeparator.foreground",
                bg.lerp_to_gamma(text, 0.25),
            )),
            input_fg: readable(input_bg, get("input.foreground", text)),
            current_line: overlay(
                "editor.lineHighlightBackground",
                bg.lerp_to_gamma(editor_fg, 0.06),
            ),
            line_number: readable(bg, get("editorLineNumber.foreground", dim)),
            active_number: readable(bg, get("editorLineNumber.activeForeground", editor_fg)),
            active_indent: bg.blend(self.get(
                &[
                    "editorIndentGuide.activeBackground1",
                    "editorIndentGuide.activeBackground",
                ],
                dim,
            )),
            bracket_bg: overlay("editorBracketMatch.background", focus.gamma_multiply(0.2)),
            bracket_border: bg.blend(get("editorBracketMatch.border", line)),
            word_highlight: overlay("editor.wordHighlightBackground", focus.gamma_multiply(0.23)),
            selection_highlight: overlay(
                "editor.selectionHighlightBackground",
                focus.gamma_multiply(0.25),
            ),
            minimap_bg: bg.blend(get("minimap.background", bg)),
            minimap_slider: self.get(
                &[
                    "minimapSlider.hoverBackground",
                    "scrollbarSlider.hoverBackground",
                ],
                dim.gamma_multiply(0.55),
            ),
            scrollbar: get("scrollbarSlider.background", dim.gamma_multiply(0.35)),
            scrollbar_hover: get("scrollbarSlider.hoverBackground", dim.gamma_multiply(0.55)),
            scrollbar_border: get("editorOverviewRuler.border", line),
            cursor: readable(bg, get("editorCursor.foreground", editor_fg)),
            indent: bg.blend(self.get(
                &[
                    "editorIndentGuide.background1",
                    "editorIndentGuide.background",
                ],
                bg.lerp_to_gamma(editor_fg, 0.18),
            )),
            find_match: overlay("editor.findMatchBackground", pair(0x634816, 0xf5c78f)),
            inactive_selection: overlay(
                "editor.inactiveSelectionBackground",
                bg.lerp_to_gamma(select, 0.55),
            ),
            diff_added_text: diff_added.blend(get(
                "diffEditor.insertedTextBackground",
                green.gamma_multiply(0.26),
            )),
            diff_removed_text: diff_removed.blend(get(
                "diffEditor.removedTextBackground",
                red.gamma_multiply(0.26),
            )),
            terminal_fg: readable(terminal_bg, get("terminal.foreground", editor_fg)),
        }
    }

    fn language_colors(&self, p: Palette, kind: Kind) -> LanguageColors {
        let get = |key: &str, fallback| self.get(&[key], fallback);
        let bg = p.bg.blend(get("editorWidget.background", p.menu));
        let fg = readable(bg, get("editorWidget.foreground", p.menu_fg));
        let border = bg.blend(get("editorWidget.border", p.surface_edge));
        let hover = bg.blend(get("editorHoverWidget.background", bg));
        let list_bg = bg.blend(get("editorSuggestWidget.background", bg));
        let list_fg = readable(list_bg, get("editorSuggestWidget.foreground", fg));
        let selected = list_bg.blend(get(
            "editorSuggestWidget.selectedBackground",
            p.list_selected,
        ));
        let peek_bg = p.panel.blend(get("peekViewEditor.background", p.panel));
        let inlay_fg=get("editorInlayHint.foreground",Color32::from_gray(150));
        let inlay_bg=get("editorInlayHint.background", get("badge.background",Color32::from_gray(120)).gamma_multiply(0.1));
        let fallback = if kind.contrast() {
            if kind.dark() { Color32::WHITE } else { Color32::BLACK }
        } else if kind.dark() {
            p.list_selected
        } else {
            p.list_selected.linear_multiply(0.95)
        };
        let range = p.bg.blend(get("editorGutter.commentRangeForeground", fallback));
        let glyph = readable(range, get("editorGutter.commentGlyphForeground", p.editor_fg));
        let overview = get("editorOverviewRuler.commentForeground", range);
        let overview_unresolved = get("editorOverviewRuler.commentUnresolvedForeground", overview);
        LanguageColors {
            comments: CommentColors {
                range,
                glyph,
                unresolved: readable(range, get("editorGutter.commentUnresolvedGlyphForeground", glyph)),
                draft: readable(range, get("editorGutter.commentDraftGlyphForeground", glyph)),
                overview,
                overview_unresolved,
                overview_draft: get("editorOverviewRuler.commentDraftForeground", overview_unresolved),
            },
            bg,
            fg,
            border,
            hover,
            hover_border: hover.blend(get("editorHoverWidget.border", border)),
            hover_text: readable(hover, get("editorHoverWidget.foreground", fg)),
            argument: readable(bg, get("editorHoverWidget.highlightForeground", p.link)),
            list_bg,
            list_fg,
            list_border: list_bg.blend(get("editorSuggestWidget.border", border)),
            selected,
            selected_fg: readable(
                selected,
                get("editorSuggestWidget.selectedForeground", get("quickInputList.focusForeground",p.strong)),
            ),
            selected_icon: self
                .colors
                .get("editorSuggestWidget.selectedIconForeground")
                .or_else(||self.colors.get("quickInputList.focusIconForeground"))
                .copied(),
            outline: selected.blend(self.get(
                &[
                    "editorSuggestWidget.focusOutline",
                    "list.focusOutline",
                    "focusBorder",
                ],
                p.focus,
            )),
            highlight: readable(
                list_bg,
                get("editorSuggestWidget.highlightForeground", p.link),
            ),
            focus_highlight: readable(
                selected,
                get("editorSuggestWidget.focusHighlightForeground", p.strong),
            ),
            symbol_background: [
                get("editor.wordHighlightTextBackground", p.word_highlight),
                p.word_highlight,
                get(
                    "editor.wordHighlightStrongBackground",
                    if p.dark {
                        Color32::from_rgba_unmultiplied(0, 73, 114, 184)
                    } else {
                        Color32::from_rgba_unmultiplied(14, 99, 156, 64)
                    },
                ),
            ],
            symbol_marker: [
                get(
                    "editorOverviewRuler.wordHighlightTextForeground",
                    p.selection_highlight,
                ),
                get(
                    "editorOverviewRuler.wordHighlightForeground",
                    Color32::from_rgba_unmultiplied(160, 160, 160, 204),
                ),
                get(
                    "editorOverviewRuler.wordHighlightStrongForeground",
                    Color32::from_rgba_unmultiplied(192, 160, 192, 204),
                ),
            ],
            symbol_mini: get("minimap.selectionOccurrenceHighlight", p.word_highlight),
            inlay_fg:[inlay_fg,get("editorInlayHint.typeForeground",inlay_fg),get("editorInlayHint.parameterForeground",inlay_fg)],
            inlay_bg:[inlay_bg,get("editorInlayHint.typeBackground",inlay_bg),get("editorInlayHint.parameterBackground",inlay_bg)],
            lens_fg:get("editorCodeLens.foreground",Color32::from_gray(if p.dark {153}else{145})),
            ghost_fg:get("editorGhostText.foreground",if p.dark{Color32::from_white_alpha(86)}else{Color32::from_black_alpha(119)}),
            ghost_bg:get("editorGhostText.background",Color32::TRANSPARENT),
            peek_bg,
            peek_title: get("peekViewTitle.background", p.current_line),
            peek_border: get("peekView.border", border),
            peek_match: peek_bg.blend(get(
                "peekViewEditor.matchHighlightBackground",
                p.link.gamma_multiply(0.25),
            )),
            peek_selected: peek_bg.blend(get(
                "peekViewResult.selectionBackground",
                p.link.gamma_multiply(0.12),
            )),
            list_focus: bg.blend(get("list.focusBackground", p.hover)),
            bulb: get(
                "editorLightBulb.foreground",
                if p.dark { rgb(0xffcc00) } else { rgb(0x885900) },
            ),
        }
    }

    fn finish(mut self, kind: Kind) -> Option<Arc<Compiled>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.colors.is_empty() && self.scopes.is_empty() {
            return None;
        }
        let colors = self.palette(kind);
        let language = self.language_colors(colors, kind);
        let fg = colors.editor_fg;
        let mut syntax = Theme::default();
        syntax.settings.foreground = Some(token(fg));
        syntax.settings.background = Some(token(colors.bg));
        // TextMate gives a later declaration precedence on a tie. Syntect
        // keeps the first equal-scoring selector instead.
        self.scopes.reverse();
        syntax.scopes = self.scopes;
        let scope_color = |scopes: &[&str]| {
            scopes.iter().find_map(|name| {
                let scope = syntect::parsing::Scope::new(name).ok()?;
                syntax
                    .scopes
                    .iter()
                    .filter_map(|item| {
                        Some((item.scope.does_match(&[scope])?, item.style.foreground?))
                    })
                    .rev()
                    .max_by_key(|(score, _)| *score)
                    .map(|(_, c)| colors.bg.blend(ui_color(c)))
            })
        };
        let value = |semantic: &str, scopes: &[&str]| {
            self.semantic
                .get(semantic)
                .and_then(|style| style.color)
                .map(|c| colors.bg.blend(c))
                .or_else(|| scope_color(scopes))
                .unwrap_or(fg)
        };
        let brackets: Vec<_> = (1..=6)
            .filter_map(|n| {
                self.colors
                    .get(&format!("editorBracketHighlight.foreground{n}"))
                    .copied()
                    .filter(|c| c.a() != 0)
            })
            .collect();
        let brackets = if !brackets.is_empty() {
            brackets
        } else if colors.dark {
            vec![rgb(0xffd700), rgb(0xda70d6), rgb(0x179fff)]
        } else {
            vec![rgb(0x0431fa), rgb(0x319331), rgb(0x7b3814)]
        };
        let code = CodeColors {
            keyword: value("keyword", &["storage.type", "keyword"]),
            flow: value("keyword", &["keyword.control", "keyword"]),
            type_name: value(
                "type",
                &["entity.name.type", "entity.name.class", "support.type"],
            ),
            variable: value(
                "variable",
                &["variable.other.readwrite", "variable.parameter", "variable"],
            ),
            method: value("function", &["entity.name.function", "support.function"]),
            constant: value(
                "variable.readonly",
                &["variable.other.constant", "entity.name.constant"],
            ),
            parameter: value(
                "parameter",
                &["variable.parameter", "entity.name.variable.parameter"],
            ),
            modifier: value("modifier", &["storage.modifier", "keyword"]),
            literal: value("keyword", &["constant.language", "constant"]),
            number: value("number", &["constant.numeric", "constant"]),
            operator: value("operator", &["keyword.operator"]),
            this: value(
                "variable.defaultLibrary",
                &["variable.language", "variable"],
            ),
            property: value(
                "property",
                &["meta.object-literal.key", "variable.other.property"],
            ),
            comment: value("comment", &["comment"]),
            string: value("string", &["string"]),
            brackets,
        };
        let semantic = self
            .semantic_enabled
            .unwrap_or(!self.semantic.is_empty())
            .then(|| crate::semantic::Rules::new(self.semantic, colors.bg, scope_color));
        Some(Arc::new(Compiled {
            semantic,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            colors,
            syntax,
            code,
            language,
        }))
    }

    fn rules(&mut self, rules: &[Value]) -> Option<()> {
        for rule in rules {
            let fg = rule["settings"]["foreground"].as_str().and_then(hex);
            let font_style = rule["settings"]["fontStyle"]
                .as_str()
                .and_then(|s| s.parse().ok());
            if fg.is_none() && font_style.is_none() {
                continue;
            }
            let scopes = match &rule["scope"] {
                Value::Array(scopes) => scopes.as_slice(),
                Value::String(_) => std::slice::from_ref(&rule["scope"]),
                Value::Null => {
                    if let Some(fg) = fg {
                        self.colors.entry("editor.foreground".into()).or_insert(fg);
                    }
                    continue;
                }
                _ => continue,
            };
            for selector in scopes
                .iter()
                .filter_map(Value::as_str)
                .flat_map(|s| s.split([',', '|']))
            {
                let selector = selector.trim();
                if self.scopes.len() >= 4096 {
                    return None;
                }
                if !selector.is_empty()
                    && selector.len() <= 256
                    && let Ok(scope) = selector.parse()
                {
                    self.scopes.push(ThemeItem {
                        scope,
                        style: StyleModifier {
                            foreground: fg.map(token),
                            font_style,
                            ..Default::default()
                        },
                    });
                }
            }
        }
        Some(())
    }

    fn plist(&mut self, bytes: Vec<u8>) -> Option<()> {
        let theme = ThemeSet::load_from_reader(&mut Cursor::new(bytes)).ok()?;
        if self.scopes.len() + theme.scopes.len() > 4096 {
            return None;
        }
        let s = theme.settings;
        for (key, value) in [
            ("editor.foreground", s.foreground),
            ("editor.background", s.background),
            ("editorCursor.foreground", s.caret),
            ("editor.lineHighlightBackground", s.line_highlight),
            ("editor.selectionBackground", s.selection),
            ("editor.findMatchBackground", s.find_highlight),
            ("editorLineNumber.foreground", s.gutter_foreground),
        ] {
            if let Some(c) = value {
                self.colors.entry(key.into()).or_insert(ui_color(c));
            }
        }
        self.scopes.extend(theme.scopes);
        Some(())
    }
}

// Includes are relative to the importing file. Normalize before touching
// the filesystem so an absolute, UNC or escaping path is never probed.
fn relative(from: &str, file: &str) -> Option<String> {
    if file.len() > 1024 || file.contains(['\\', ':']) || file.chars().any(char::is_control) {
        return None;
    }
    let mut segments: Vec<_> = from.split('/').collect();
    segments.pop();
    for part in file.split('/') {
        match part {
            "." => {}
            ".." => {
                segments.pop()?;
            }
            "" => return None,
            s if s.ends_with(['.', ' ']) || segments.len() >= 64 => return None,
            s => segments.push(s),
        }
    }
    let file = segments.join("/");
    let ext = file.rsplit_once('.')?.1;
    ["json", "jsonc", "tmTheme"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
        .then_some(file)
}

const MIB: usize = 1024 * 1024;

fn read_file(root: &Path, path: &str) -> Option<Vec<u8>> {
    let path = root.join(path).canonicalize().ok()?;
    if !path.starts_with(root) || !path.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take((2 * MIB + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= 2 * MIB).then_some(bytes)
}

fn compile(
    path: &str,
    kind: Kind,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Option<Arc<Compiled>> {
    // Collect the inheritance chain before merging so child settings win.
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut path = relative("", path)?;
    let mut remaining = 6 * MIB;
    let mut data = Data::default();
    loop {
        if chain.len() >= 12 || !seen.insert(path.clone()) {
            return None;
        }
        let bytes = read(&path)?;
        remaining = remaining.checked_sub(bytes.len())?;
        if path.to_ascii_lowercase().ends_with(".tmtheme") {
            data.plist(bytes)?;
            break;
        }
        let obj: Value = import::jsonc(std::str::from_utf8(&bytes).ok()?).ok()?;
        let include = obj.get("include").map(Value::as_str);
        let parent = match include {
            Some(name) => Some(relative(&path, name?)?),
            None => None,
        };
        chain.push((path, obj));
        path = match parent {
            Some(path) => path,
            None => break,
        };
    }
    for (path, obj) in chain.into_iter().rev() {
        if let Some(colors) = obj["colors"].as_object() {
            for (name, value) in colors {
                if let Some(c) = value.as_str().and_then(hex) {
                    data.colors.insert(name.clone(), c);
                } else if value.is_null() || value == "default" {
                    data.colors.remove(name);
                }
            }
        }
        match &obj["tokenColors"] {
            Value::Array(rules) => data.rules(rules)?,
            Value::String(name) => {
                let bytes = read(&relative(&path, name)?)?;
                remaining = remaining.checked_sub(bytes.len())?;
                data.plist(bytes)?;
            }
            _ => {}
        }
        if let Some(enabled) = obj["semanticHighlighting"].as_bool() {
            data.semantic_enabled = Some(enabled);
            if !enabled {
                data.semantic.clear();
            }
        }
        if data.semantic_enabled != Some(false)
            && let Some(overrides) = obj["semanticTokenColors"].as_object()
        {
            for (name, value) in overrides {
                if name.len() > 256 || data.semantic.len() >= 1024 {
                    continue;
                }
                let color = value
                    .as_str()
                    .or_else(|| value["foreground"].as_str())
                    .and_then(hex);
                data.semantic.insert(
                    name.clone(),
                    crate::semantic::Patch::from_theme(value, color),
                );
            }
        }
    }
    data.finish(kind)
}

// Changing the enabled package set drops the old receiver. A disabled or
// replaced extension cannot race a later scan and restore its colors.
#[derive(Clone, PartialEq, Eq)]
struct Source {
    id: String,
    version: String,
    root: PathBuf,
}

fn installed(sources: &[Source]) -> Vec<Entry> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut remaining = 32 * MIB;
    for source in sources {
        let Some(root) = source.root.canonicalize().ok() else {
            continue;
        };
        let json = |file| {
            read_file(&root, file)
                .and_then(|b| import::jsonc::<Value>(std::str::from_utf8(&b).ok()?).ok())
        };
        let Some(manifest) = json("package.json") else {
            continue;
        };
        let Some(themes) = manifest["contributes"]["themes"].as_array() else {
            continue;
        };
        let nls = json("package.nls.json").unwrap_or_default();
        for row in themes {
            if seen.len() >= 256 || remaining == 0 {
                break;
            }
            let Some(path) = row["path"].as_str().and_then(|s| relative("", s)) else {
                continue;
            };
            let Ok(kind) = serde_json::from_value::<Kind>(row["uiTheme"].clone()) else {
                continue;
            };
            let id = row["id"].as_str();
            let Some(mut name) = row["label"].as_str().or(id) else {
                continue;
            };
            if let Some(k) = name.strip_prefix('%').and_then(|s| s.strip_suffix('%')) {
                name = nls[k].as_str().or(id).unwrap_or(name);
            }
            let name = name.trim();
            if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                continue;
            }
            let key = id.unwrap_or(name);
            if key.len() > 256 || key.chars().any(char::is_control) {
                continue;
            }
            let id = format!("{}/{}", source.id, key);
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(theme) = compile(&path, kind, |file| {
                let bytes = read_file(&root, file)?;
                remaining = remaining.saturating_sub(bytes.len());
                (remaining > 0).then_some(bytes)
            }) else {
                continue;
            };
            result.push(Entry {
                name: name.into(),
                id: Some(id),
                source: source.id.clone(),
                path,
                kind,
                preview: [
                    theme.colors.bg,
                    theme.code.keyword,
                    theme.code.method,
                    theme.code.string,
                    theme.colors.editor_fg,
                ],
                compiled: OnceLock::from(theme),
                installed: true,
            });
        }
    }
    result.sort_by_cached_key(|e| e.name.to_lowercase());
    result
}

#[derive(Default)]
pub struct Manager {
    sources: Vec<Source>,
    pending: Option<Receiver<Vec<Entry>>>,
    extra: Vec<Entry>,
    selected: usize,
    picker: Option<Picker>,
}

impl Manager {
    pub fn is_open(&self) -> bool {
        self.picker.is_some()
    }

    fn entries(&self) -> impl Iterator<Item = &Entry> {
        BUILTINS.iter().chain(&self.extra)
    }
    fn entry(&self, n: usize) -> &Entry {
        BUILTINS
            .get(n)
            .or_else(|| self.extra.get(n.saturating_sub(BUILTINS.len())))
            .unwrap_or(&BUILTINS[0])
    }
    fn saved(&self, name: &str) -> usize {
        let name = match name.trim() {
            "Default Dark" => DEFAULT,
            "Default Light" => "Light 2026",
            name => name,
        };
        self.entries()
            .position(|e| {
                e.key().eq_ignore_ascii_case(name)
                    || e.name.eq_ignore_ascii_case(name)
                    || e.key()
                        .split_once('/')
                        .is_some_and(|(_, key)| key.eq_ignore_ascii_case(name))
                    || name
                        .strip_prefix("Default ")
                        .is_some_and(|s| e.name.eq_ignore_ascii_case(s))
            })
            .unwrap_or(0)
    }

    fn refresh(&mut self, ctx: &Context, packages: &[Package]) {
        let enabled = packages
            .iter()
            .filter(|p| p.enabled && p.features.iter().any(|k| k == "themes"));
        if !enabled
            .clone()
            .map(|p| (&p.id, &p.version, &p.path))
            .eq(self.sources.iter().map(|s| (&s.id, &s.version, &s.root)))
        {
            self.pending = None;
            self.extra.clear();
            if let Some(p) = &mut self.picker
                && p.preview.is_some_and(|n| n >= BUILTINS.len())
            {
                p.preview = None;
            }
            self.sources = enabled
                .map(|p| Source {
                    id: p.id.clone(),
                    version: p.version.clone(),
                    root: p.path.clone(),
                })
                .collect();
            if !self.sources.is_empty() {
                let snapshot = self.sources.clone();
                let (tx, rx) = mpsc::channel();
                self.pending = Some(rx);
                let ctx = ctx.clone();
                thread::spawn(move || {
                    if tx.send(installed(&snapshot)).is_ok() {
                        ctx.request_repaint();
                    }
                });
            }
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(extra) => {
                    self.extra = extra;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
    }

    fn sync(&mut self, ctx: &Context, prefs: &crate::Settings) {
        self.selected = self
            .picker
            .as_ref()
            .and_then(|p| p.preview)
            .unwrap_or_else(|| {
                self.saved(prefs.color_for(ctx.system_theme(), prefs.auto_detect_color_scheme))
            });
        activate(ctx, self.entry(self.selected).load());
    }

    fn open(&mut self, ctx: &Context, prefs: &crate::Settings) {
        style::clear_focus(ctx);
        let detect = prefs.auto_detect_color_scheme;
        self.picker = Some(Picker {
            query: String::new(),
            preview: Some(self.saved(prefs.color_for(ctx.system_theme(), detect))),
            focus: true,
            browse: false,
            detect,
            order: Vec::new(),
            results: Vec::new(),
            previous_query: String::new(),
        });
        ctx.request_repaint();
    }

    fn show(&mut self, ctx: &Context, prefs: &mut crate::Settings) -> Outcome {
        let Some(mut picker) = self.picker.take() else {
            return Outcome::Preview;
        };
        let outcome = picker.show(ctx, self, prefs);
        match outcome {
            Outcome::Preview => self.picker = Some(picker),
            Outcome::Cancel | Outcome::Commit(_, _) | Outcome::Browse(_) | Outcome::Settings => {
                if let Outcome::Commit(n, detect) = outcome {
                    prefs.save_color(ctx.system_theme(), detect, self.entry(n).key().to_owned());
                }
                style::clear_focus(ctx);
                ctx.request_repaint();
            }
        }
        // On cancel, settings or browse, restore the committed theme for
        // the current OS appearance, even if it changed while previewing.
        self.sync(ctx, prefs);
        outcome
    }
}

impl crate::Settings {
    fn color_for(&self, mode: Option<Appearance>, detect: bool) -> &str {
        match (detect, mode) {
            (true, Some(Appearance::Dark)) => &self.preferred_dark_theme,
            (true, Some(Appearance::Light)) => &self.preferred_light_theme,
            _ => &self.color_theme,
        }
    }
    fn save_color(&mut self, mode: Option<Appearance>, detect: bool, theme: String) {
        self.auto_detect_color_scheme = detect;
        match (detect, mode) {
            (true, Some(Appearance::Dark)) => self.preferred_dark_theme = theme,
            (true, Some(Appearance::Light)) => self.preferred_light_theme = theme,
            _ => self.color_theme = theme,
        }
    }
}

impl App {
    pub(super) fn sync_theme(&mut self, ctx: &Context) {
        self.themes.refresh(ctx, &self.extensions.packages);
        self.themes.sync(ctx, &self.prefs);
    }
    pub(super) fn open_theme_picker(&mut self, ctx: &Context) {
        self.themes.open(ctx, &self.prefs);
    }
    pub(super) fn theme_picker(&mut self, ctx: &Context) {
        match self.themes.show(ctx, &mut self.prefs) {
            Outcome::Browse(filter) => {
                self.action(ctx, crate::Action::Extensions);
                self.extensions.query = format!("category:Themes {filter}").trim_end().to_owned();
                self.extensions.search_market(ctx, false);
            }
            Outcome::Settings => self.action(ctx, crate::Action::Settings),
            _ => {}
        }
    }
    pub(super) fn extension_theme_kind(&self) -> u8 {
        match self.themes.entry(self.themes.selected).kind {
            Kind::Light => 1,
            Kind::Dark => 2,
            Kind::ContrastDark => 3,
            Kind::ContrastLight => 4,
        }
    }
    pub(super) fn theme_name(&self) -> &str {
        &self.themes.entry(self.themes.selected).name
    }
}

struct Picker {
    query: String,
    preview: Option<usize>,
    focus: bool,
    browse: bool,
    detect: bool,
    order: Vec<usize>,
    results: Vec<usize>,
    previous_query: String,
}

enum Outcome {
    Preview,
    Commit(usize, bool),
    Cancel,
    Browse(String),
    Settings,
}

const PICK_ROW: f32 = 22.;
const MODE_ICON: &str = "\u{eac6}"; // Codicon color-mode.

impl Entry {
    fn group(&self) -> u8 {
        let group = if self.kind.contrast() {
            2
        } else if self.kind.dark() {
            1
        } else {
            0
        };
        if !self.installed && self.source.starts_with("vscode.") {
            group
        } else {
            group + 3
        }
    }
    fn group_label(&self) -> &'static str {
        match self.group() {
            0 => "light themes",
            1 => "dark themes",
            2 => "high contrast themes",
            3 => "more light themes",
            4 => "more dark themes",
            _ => "more high contrast themes",
        }
    }
    fn description(&self) -> &str {
        match self.name.as_str() {
            "Light 2026" => "Default Light",
            "Dark 2026" => "Default Dark",
            _ if self.installed => self.source.split('.').next().unwrap_or(&self.source),
            _ => self
                .id
                .as_deref()
                .filter(|s| *s != self.name)
                .unwrap_or_default(),
        }
    }
}
impl Picker {
    fn refresh(&mut self, manager: &Manager) {
        let size = BUILTINS.len() + manager.extra.len();
        if self.order.len() == size && self.previous_query == self.query {
            return;
        }
        if self.order.len() != size {
            self.order = (0..size).collect();
            self.order.sort_by_cached_key(|index| {
                let e = manager.entry(*index);
                let preferred = matches!(e.name.as_str(), "Dark 2026" | "Light 2026");
                (e.group(), !preferred, e.name.to_lowercase())
            });
        }
        let query = self.query.to_lowercase();
        self.results.clear();
        self.results.extend(self.order.iter().copied().filter(|n| {
            if query.trim().is_empty() {
                return true;
            }
            let e = manager.entry(*n);
            let text = format!(
                "{} {} {} {} {} {}",
                e.name,
                e.kind.label(),
                e.description(),
                e.source,
                e.path,
                if e.installed { "installed" } else { "built-in" }
            )
            .to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        }));
        self.previous_query.clone_from(&self.query);
    }

    fn show(&mut self, ctx: &Context, manager: &Manager, prefs: &crate::Settings) -> Outcome {
        let first = std::mem::take(&mut self.focus);
        let id = Id::new("workbench.colorTheme");
        let p = style::palette();
        let screen = ctx.content_rect();
        let width = (screen.width() - 26.).clamp(110., 588.);
        let height = (screen.height() * 0.406)
            .round()
            .clamp(44., 440.)
            .min((screen.height() - 59.).max(PICK_ROW));
        let page = ((height / PICK_ROW).floor() as isize - 1).max(1);
        let (delta, accept, cancel, moved) = ctx.input_mut(|i| {
            let mut key = |k| i.count_and_consume_key(Modifiers::NONE, k) as isize;
            let delta = key(Key::ArrowDown) - key(Key::ArrowUp)
                + page * (key(Key::PageDown) - key(Key::PageUp));
            (
                delta,
                !first && key(Key::Enter) > 0,
                key(Key::Escape) > 0,
                i.pointer.delta().length_sq() > 0.,
            )
        });
        if cancel {
            return Outcome::Cancel;
        }
        let mut outcome = Outcome::Preview;
        let modal = Modal::new(id)
            .area(
                Modal::default_area(id)
                    .default_size(vec2(width + 14., height + 41.))
                    .anchor(Align2::CENTER_TOP, [1., 6.]),
            )
            .backdrop_color(Color32::TRANSPARENT)
            .frame(
                Frame::popup(&ctx.style())
                    .fill(p.quick_bg)
                    .shadow(epaint::Shadow {
                        offset: [0, 3],
                        blur: 12,
                        spread: 0,
                        color: Color32::from_black_alpha(40),
                    })
                    .stroke(Stroke::new(1f32, p.line))
                    .inner_margin(Margin {
                        left: 6,
                        right: 0,
                        top: 6,
                        bottom: 0,
                    })
                    .corner_radius(7),
            )
            .show(ctx, |ui| {
                ui.set_width(width + 6.);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let (top, _) = ui.allocate_exact_size(vec2(width, 27.), Sense::hover());
                let field = Rect::from_min_max(top.min, top.max - vec2(27., 0.));
                ui.painter().rect(
                    field,
                    4,
                    p.input_bg,
                    Stroke::new(1f32, p.focus),
                    StrokeKind::Inside,
                );
                let input = ui.place(
                    field.shrink2(vec2(7., 2.)),
                    TextEdit::singleline(&mut self.query)
                        .id(id.with("filter"))
                        .font(FontId::proportional(13.))
                        .hint_text(
                            RichText::new(if self.detect {
                                "Select Color Theme (detect system color mode enabled)"
                            } else {
                                "Select Color Theme (detect system color mode disabled)"
                            })
                            .color(p.dim.gamma_multiply(0.65)),
                        )
                        .text_color(p.input_fg)
                        .vertical_align(Align::Center)
                        .char_limit(180)
                        .frame(false)
                        .margin(0)
                        .desired_width(field.width() - 14.),
                );
                input.request_focus();
                self.refresh(manager);
                let mode_rect =
                    Rect::from_center_size(top.right_center() - vec2(11., 0.), Vec2::splat(22.));
                let mode = ui
                    .interact(mode_rect, id.with("mode"), Sense::click())
                    .on_hover_text(if self.detect {
                        "Stop following the system color mode. Press Enter to save."
                    } else {
                        "Follow the system color mode. Press Enter to save."
                    })
                    .on_hover_cursor(CursorIcon::PointingHand);
                let (hover, press) = style::button_motion(ui, &mode);
                if self.detect {
                    ui.painter().rect_filled(mode_rect, 4, p.select);
                }
                if hover > 0. {
                    ui.painter().rect_filled(
                        mode_rect.shrink(press),
                        4,
                        p.hover.gamma_multiply(hover),
                    );
                }
                ui.painter().text(
                    mode_rect.center(),
                    Align2::CENTER_CENTER,
                    MODE_ICON,
                    FontId::proportional(16.),
                    p.dim.lerp_to_gamma(p.quick_fg, hover),
                );
                let mut scroll = first || input.changed() || delta != 0;
                if mode.clicked() {
                    self.detect = !self.detect;
                    self.query.clear();
                    self.refresh(manager);
                    self.preview =
                        Some(manager.saved(prefs.color_for(ctx.system_theme(), self.detect)));
                    self.browse = false;
                    scroll = true;
                    ctx.request_repaint();
                }
                ui.add_space(6.);
                let len = self.results.len() + 1;
                let current = if self.browse && !input.changed() {
                    0
                } else if input.changed() {
                    1.min(len - 1)
                } else {
                    self.results
                        .iter()
                        .position(|n| Some(*n) == self.preview)
                        .map_or(1.min(len - 1), |i| i + 1)
                };
                let index = (current as isize + delta).rem_euclid(len as isize) as usize;
                self.browse = index == 0;
                self.preview = index.checked_sub(1).map(|i| self.results[i]);
                let mut scroller = ScrollArea::vertical()
                    .id_salt(id.with("list"))
                    .max_height(height)
                    .auto_shrink([false, true]);
                if first || input.changed() {
                    scroller = scroller.vertical_scroll_offset(0.);
                }
                let style = &mut ui.style_mut().spacing.scroll;
                style.floating = true;
                style.bar_width = 8.;
                style.floating_width = 8.;
                style.dormant_handle_opacity = 0.08;
                let list_bounds =
                    Rect::from_min_size(ui.next_widget_position(), vec2(width + 6., height));
                scroller.show(ui, |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(list_bounds));
                    let mut group = None;
                    for row in 0..len {
                        let (r, response) =
                            ui.allocate_exact_size(vec2(width, PICK_ROW), Sense::click());
                        let hovered = response.hovered();
                        if hovered && moved && !scroll {
                            self.browse = row == 0;
                            self.preview = row.checked_sub(1).map(|i| self.results[i]);
                        }
                        let active = if row == 0 {
                            self.browse
                        } else {
                            self.preview == Some(self.results[row - 1])
                        };
                        if active && scroll && (!first || r.bottom() > ui.clip_rect().bottom()) {
                            response.scroll_to_me(None);
                        }
                        response.widget_info(|| {
                            WidgetInfo::labeled(
                                WidgetType::SelectableLabel,
                                true,
                                if row == 0 {
                                    "Browse Additional Color Themes…"
                                } else {
                                    &manager.entry(self.results[row - 1]).name
                                },
                            )
                        });
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        let clicked = response.clicked() || (accept && active);
                        if row == 0 {
                            if ui.is_rect_visible(r) {
                                let paint = ui.painter_at(r);
                                if active || hovered {
                                    paint.rect_filled(
                                        r,
                                        3,
                                        if active { p.quick_selected } else { p.hover },
                                    );
                                }
                                let fg = if active {
                                    p.quick_selected_fg
                                } else {
                                    p.quick_fg
                                };
                                paint.text(
                                    r.left_center() + vec2(16., 0.),
                                    Align2::CENTER_CENTER,
                                    icons::ADD,
                                    FontId::proportional(16.),
                                    if active { fg } else { p.dim },
                                );
                                paint.text(
                                    r.left_center() + vec2(28., -1.),
                                    Align2::LEFT_CENTER,
                                    "Browse Additional Color Themes…",
                                    FontId::proportional(13.),
                                    fg,
                                );
                            }
                            if clicked {
                                outcome = Outcome::Browse(self.query.trim().to_owned());
                            }
                            continue;
                        }
                        let n = self.results[row - 1];
                        let entry = manager.entry(n);
                        let header = group != Some(entry.group());
                        group = Some(entry.group());
                        if ui.is_rect_visible(r) {
                            let gear = paint_row(ui, r, entry, active, hovered, header);
                            if gear {
                                outcome = Outcome::Settings;
                            } else if clicked {
                                outcome = Outcome::Commit(n, self.detect);
                            }
                        } else if clicked {
                            outcome = Outcome::Commit(n, self.detect);
                        }
                    }
                });
            });
        if !first && modal.backdrop_response.clicked() {
            return Outcome::Cancel;
        }
        outcome
    }
}

fn paint_row(ui: &mut Ui, r: Rect, e: &Entry, active: bool, hovered: bool, header: bool) -> bool {
    let p = style::palette();
    let paint = ui.painter_at(r);
    let r = r.shrink2(vec2(0., 0.5));
    if header {
        paint.hline(r.x_range(), r.top(), Stroke::new(1f32, p.line));
    }
    if active || hovered {
        paint.rect_filled(r, 3, if active { p.quick_selected } else { p.hover });
    }
    let fg = if active {
        p.quick_selected_fg
    } else {
        p.quick_fg
    };
    if active && contrast(p.quick_bg, p.quick_selected) < 1.3 {
        paint.rect_stroke(r, 3, Stroke::new(1f32, p.focus), StrokeKind::Inside);
    }
    let detail = if active { fg } else { p.dim };
    let y = r.center().y - if header { 0. } else { 1. };
    let mut right = r.right() - 4.;
    let mut clicked = false;
    if active && r.width() >= 220. {
        let rect = Rect::from_center_size(pos2(right - 10., y), Vec2::splat(20.));
        let button = ui
            .interact(
                rect,
                ui.id().with(("theme-settings", e.key())),
                Sense::click(),
            )
            .on_hover_text("Open Color Theme Settings")
            .on_hover_cursor(CursorIcon::PointingHand);
        let (hover, press) = style::button_motion(ui, &button);
        if hover > 0. {
            paint.rect_filled(rect.shrink(press), 3, fg.gamma_multiply(0.13 * hover));
        }
        paint.text(
            rect.center(),
            Align2::CENTER_CENTER,
            icons::GEAR,
            FontId::proportional(16.),
            fg,
        );
        right -= 24.;
        clicked = button.clicked();
    }
    if header && r.width() >= 355. {
        let label = paint.text(
            pos2(right, y),
            Align2::RIGHT_CENTER,
            e.group_label(),
            FontId::proportional(11.),
            detail,
        );
        right = label.left() - 8.;
    }
    if e.group() >= 3 && r.width() >= 400. {
        let chip = Rect::from_center_size(pos2(right - 19., y), vec2(36., 14.));
        paint.rect_filled(chip, 3, e.preview[0]);
        paint.rect_stroke(
            chip,
            3,
            Stroke::new(1f32, fg.gamma_multiply(0.23)),
            StrokeKind::Inside,
        );
        for (i, c) in e.preview[1..].iter().enumerate() {
            let at = pos2(chip.left() + 7.5 + i as f32 * 7., y);
            paint.rect_filled(Rect::from_center_size(at, vec2(5., 6.)), 1, *c);
        }
        right = chip.left() - 8.;
    }
    let label = Rect::from_min_max(pos2(r.left() + 9., r.top()), pos2(right, r.bottom()));
    let text = paint.with_clip_rect(label);
    let name = text.text(
        label.left_center(),
        Align2::LEFT_CENTER,
        &e.name,
        FontId::proportional(13.),
        fg,
    );
    if !e.description().is_empty() {
        text.text(
            name.right_center() + vec2(6., 0.),
            Align2::LEFT_CENTER,
            e.description(),
            FontId::proportional(12.),
            detail,
        );
    }
    clicked
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn catalog_has_complete_readable_workbench_and_syntax_palettes() {
        let mut keys = HashSet::new();
        assert_eq!(BUILTINS[0].name, DEFAULT);
        assert!(BUILTINS.len() >= 46);
        for entry in BUILTINS.iter() {
            assert!(keys.insert(entry.key()), "duplicate {}", entry.name);
            let theme = entry.load();
            let p = theme.colors;
            assert_eq!(p.bg, entry.preview[0], "{}", entry.name);
            assert_eq!(p.dark, entry.kind.dark());
            assert_eq!(theme.syntax.settings.foreground, Some(token(p.editor_fg)));
            assert!(!theme.syntax.scopes.is_empty() && !theme.code.brackets.is_empty());
            for (bg, fg) in [
                (p.bg, p.editor_fg),
                (p.bg, p.cursor),
                (p.bg, p.line_number),
                (p.panel, p.text),
                (p.panel, p.dim),
                (p.panel, p.link),
                (p.menu, p.menu_fg),
                (p.input_bg, p.input_fg),
                (p.activity_bg, p.activity_fg),
                (p.activity_bg, p.activity_dim),
                (p.title_bg, p.title_fg),
                (p.status_bg, p.status_fg),
                (p.cmd_bg, p.cmd_fg),
                (p.blue, p.button_fg),
                (p.button_hover, p.button_fg),
                (p.banner, p.banner_fg),
                (p.terminal_bg, p.terminal_fg),
                (p.quick_bg, p.quick_fg),
                (p.quick_selected, p.quick_selected_fg),
                (p.tab_inactive, p.tab_inactive_fg),
            ] {
                assert!(
                    contrast(bg, fg) >= 3.,
                    "{} {:?} on {:?}",
                    entry.name,
                    fg,
                    bg
                );
            }
            assert!(contrast(p.select, p.editor_fg) >= 2.5, "{}", entry.name);
        }
        let dark = default_theme();
        assert_eq!(dark.colors.panel, rgb(0x191a1b));
        assert_eq!(dark.colors.bg, rgb(0x121314));
        assert_eq!(dark.colors.editor_fg, rgb(0xbbbebf));
        assert_eq!(dark.colors.blue, rgb(0x297aa0));
        assert_eq!(dark.code.method, rgb(0xd2a8ff));
        let light = BUILTINS[1].load();
        assert_eq!(light.colors.panel, rgb(0xfafafd));
        assert_eq!(light.colors.editor_fg, rgb(0x202020));
        assert_eq!(light.code.method, rgb(0x8250df));
    }

    #[test]
    fn extension_theme_resolves_localized_jsonc_and_child_scope_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("themes")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{
            "contributes":{"themes":[
                {"id":"a","label":"%theme%","uiTheme":"vs","path":"./themes/child.json"},
                {"label":"Escapes","uiTheme":"vs","path":"../outside.json"},
                {"label":"Loop","uiTheme":"vs","path":"./cycle.json"},
                {"label":"Missing","uiTheme":"vs","path":"./unknown.json"}
            ]}
        }"#,
        )
        .unwrap();
        fs::write(root.join("package.nls.json"), r#"{"theme":"My Light"}"#).unwrap();
        fs::write(root.join("cycle.json"), r#"{"include":"cycle.json"}"#).unwrap();
        fs::write(
            root.join("base.jsonc"),
            r##"{
            // A comment and trailing comma
            "colors":{"editor.background":"#fed","sideBar.background":"#fefefe",},
            "tokenColors":[{"scope":"comment","settings":{"foreground":"#008000"}}],
        }"##,
        )
        .unwrap();
        fs::write(root.join("themes/child.json"),r##"{
            "include":"../base.jsonc",
            "colors":{"editor.foreground":"#123","editorBracketHighlight.foreground1":"#456"},
            "tokenColors":[{"scope":["comment, string","entity.name.type"],"settings":{"foreground":"#a00","fontStyle":"bold italic underline"}}],
            "semanticTokenColors":{"function":{"foreground":"#456789"}}
        }"##).unwrap();
        let extra = installed(&[Source {
            id: "sample.themes".into(),
            version: "1".into(),
            root: root.to_path_buf(),
        }]);
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].name, "My Light");
        let theme = extra[0].load();
        assert_eq!(theme.colors.bg, rgb(0xffeedd));
        assert_eq!(theme.colors.panel, rgb(0xfefefe));
        assert_eq!(theme.colors.editor_fg, rgb(0x112233));
        assert_eq!(theme.code.method, rgb(0x456789));
        assert_eq!(theme.code.type_name, rgb(0xaa0000));
        assert_eq!(theme.code.brackets, vec![rgb(0x445566)]);
        let scope = syntect::parsing::Scope::new("comment.line").unwrap();
        let hl = syntect::highlighting::Highlighter::new(&theme.syntax);
        assert!(
            hl.style_for_stack(&[scope])
                .font_style
                .contains(syntect::highlighting::FontStyle::ITALIC)
        );
        assert_eq!(
            hl.style_for_stack(&[scope]).foreground,
            token(rgb(0xaa0000))
        );
        let mut manager = Manager {
            extra,
            ..Default::default()
        };
        let ctx = Context::default();
        let settings = crate::Settings {
            color_theme: "sample.themes/a".to_owned(),
            ..Default::default()
        };
        manager.sync(&ctx, &settings);
        assert_eq!(style::palette().bg, rgb(0xffeedd));
        manager.extra.clear();
        manager.sync(&ctx, &settings);
        assert_eq!(current_id(), default_theme().id);
    }

    #[test]
    fn reject_invalid_colors_and_escaping_includes() {
        assert_eq!(
            hex("#408c"),
            Some(Color32::from_rgba_unmultiplied(68, 0, 136, 204))
        );
        assert_eq!(hex("#00000000"), Some(Color32::TRANSPARENT));
        for s in ["#red", "#12", "#xxx000", "#aaa9x", "#888888888", "none"] {
            assert_eq!(hex(s), None);
        }
        for file in [
            "../../a.json",
            "/etc/test.json",
            r"C:\a.json",
            r"\\remote\file.json",
            "https://example.test/a.json",
            "../a.js",
        ] {
            assert!(relative("theme/base.json", file).is_none());
        }
        let mut calls = 0;
        assert!(
            compile("theme.json", Kind::Dark, |_| {
                calls += 1;
                Some(br#"{"include":"../external.json"}"#.to_vec())
            })
            .is_none()
        );
        assert_eq!(calls, 1);
    }

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }
    fn frame(
        ctx: &Context,
        manager: &mut Manager,
        saved: &mut crate::Settings,
        events: Vec<Event>,
    ) {
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                manager.sync(ctx, saved);
                manager.show(ctx, saved);
            },
        );
    }

    #[test]
    fn desktop_picker_geometry_order_and_browse_action_match_the_workbench() {
        let ctx = Context::default();
        let mut manager = Manager::default();
        let mut saved = crate::Settings::default();
        manager.open(&ctx, &saved);
        let draw = |manager: &mut Manager, saved: &mut crate::Settings, events| {
            let mut action = Outcome::Preview;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                manager.sync(ctx, saved);
                let result = manager.show(ctx, saved);
                if !matches!(result, Outcome::Preview) {
                    action = result;
                }
            });
            action
        };
        draw(&mut manager, &mut saved, vec![]);
        draw(&mut manager, &mut saved, vec![]);
        let rect = ctx
            .memory(|m| m.area_rect(Id::new("workbench.colorTheme")))
            .unwrap();
        assert_eq!(rect.min, pos2(420., 6.));
        assert_eq!(rect.size(), vec2(602., 406.));
        let list = &manager.picker.as_ref().unwrap().results;
        assert_eq!(
            list.iter()
                .take(8)
                .map(|&i| manager.entry(i).name.as_str())
                .collect::<Vec<_>>(),
            [
                "Light 2026",
                "Light (Visual Studio)",
                "Light Modern",
                "Light+",
                "Quiet Light",
                "Solarized Light",
                "Dark 2026",
                "Abyss"
            ]
        );
        let pos = pos2(492., 57.);
        let click = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        draw(&mut manager, &mut saved, click(true));
        let outcome = draw(&mut manager, &mut saved, click(false));
        assert!(matches!(outcome,Outcome::Browse(filter) if filter.is_empty()));
        assert!(!manager.is_open());
        assert_eq!(saved.color_theme, DEFAULT);
    }

    #[test]
    fn follow_os_setting_previews_and_commits_each_scheme_independently() {
        let ctx = Context::default();
        let mut manager = Manager::default();
        let mut prefs = crate::Settings {
            color_theme: "Abyss".to_owned(),
            preferred_dark_theme: DEFAULT.to_owned(),
            preferred_light_theme: "Solarized Light".to_owned(),
            ..Default::default()
        };
        let draw = |manager: &mut Manager, prefs: &mut crate::Settings, scheme, events| {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                    system_theme: Some(scheme),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    manager.sync(ctx, prefs);
                    manager.show(ctx, prefs);
                },
            );
        };
        let pointer = |pressed| {
            let pos = pos2(1004., 26.);
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        let light = Appearance::Light;
        let dark = Appearance::Dark;
        draw(&mut manager, &mut prefs, light, vec![]);
        assert_eq!(manager.entry(manager.selected).name, "Abyss");
        manager.open(&ctx, &prefs);
        draw(&mut manager, &mut prefs, light, vec![]);
        draw(&mut manager, &mut prefs, light, vec![]);
        draw(&mut manager, &mut prefs, light, pointer(true));
        draw(&mut manager, &mut prefs, light, pointer(false));
        assert_eq!(manager.entry(manager.selected).name, "Solarized Light");
        assert!(!prefs.auto_detect_color_scheme);
        draw(
            &mut manager,
            &mut prefs,
            light,
            vec![Event::Text("Quiet Light".into())],
        );
        draw(&mut manager, &mut prefs, light, vec![key(Key::Enter)]);
        assert!(prefs.auto_detect_color_scheme);
        assert_eq!(prefs.preferred_light_theme, "Quiet Light");
        assert_eq!(prefs.preferred_dark_theme, DEFAULT);
        assert_eq!(prefs.color_theme, "Abyss");
        let mut prefs: crate::Settings =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        draw(&mut manager, &mut prefs, dark, vec![]);
        assert!(style::palette().dark);
        assert_eq!(manager.entry(manager.selected).name, DEFAULT);
        manager.open(&ctx, &prefs);
        draw(&mut manager, &mut prefs, dark, vec![]);
        draw(&mut manager, &mut prefs, dark, pointer(true));
        draw(&mut manager, &mut prefs, dark, pointer(false));
        assert_eq!(manager.entry(manager.selected).name, "Abyss");
        draw(&mut manager, &mut prefs, light, vec![key(Key::Escape)]);
        assert!(prefs.auto_detect_color_scheme);
        assert_eq!(manager.entry(manager.selected).name, "Quiet Light");
        assert!(!style::palette().dark);
        activate(&ctx, default_theme());
    }

    #[test]
    fn keyboard_preview_filter_cancel_commit_and_restore() {
        let ctx = Context::default();
        let mut manager = Manager::default();
        let mut saved = crate::Settings::default();
        manager.open(&ctx, &saved);
        frame(&ctx, &mut manager, &mut saved, vec![]);
        // Light themes immediately precede the selected dark group.
        frame(&ctx, &mut manager, &mut saved, vec![key(Key::ArrowUp)]);
        assert!(manager.is_open());
        assert!(!style::palette().dark);
        assert!(!ctx.style().visuals.dark_mode);
        assert_eq!(saved.color_theme, DEFAULT);
        frame(&ctx, &mut manager, &mut saved, vec![key(Key::Escape)]);
        assert!(!manager.is_open());
        assert_eq!(current_id(), default_theme().id);
        assert_eq!(saved.color_theme, DEFAULT);
        manager.open(&ctx, &saved);
        frame(&ctx, &mut manager, &mut saved, vec![]);
        frame(
            &ctx,
            &mut manager,
            &mut saved,
            vec![Event::Text("latte catp".into())],
        );
        assert_eq!(style::palette().bg, rgb(0xeff1f5));
        assert_eq!(saved.color_theme, DEFAULT);
        frame(&ctx, &mut manager, &mut saved, vec![key(Key::Enter)]);
        assert_eq!(saved.color_theme, "Catppuccin Latte");
        assert!(!manager.is_open());
        activate(&ctx, default_theme());
        Manager::default().sync(&ctx, &saved);
        assert_eq!(style::palette().bg, rgb(0xeff1f5));
        activate(&ctx, default_theme());
    }
}
