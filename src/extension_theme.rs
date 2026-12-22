//! Expose a snapshot of the active editor palette without sending theme
//! manifests, package paths, or any of the user's other settings to a webview.
use super::*;

fn css(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}
impl App {
    pub(super) fn extension_theme_key(&self) -> (u64, u32, bool) {
        (
            crate::theme::current_id(),
            self.prefs.size.to_bits(),
            self.prefs.motion,
        )
    }
    pub(super) fn extension_theme(&self) -> Value {
        let p = colors();
        let colors = [
            ("foreground", p.text),
            ("descriptionForeground", p.dim),
            ("errorForeground", p.red),
            ("focusBorder", p.focus),
            ("selection-background", p.select),
            ("icon-foreground", p.text),
            ("disabledForeground", p.dim),
            ("textLink-foreground", p.link),
            ("textLink-activeForeground", p.link),
            ("textPreformat-foreground", p.editor_fg),
            ("textCodeBlock-background", p.panel),
            ("textBlockQuote-background", p.panel),
            ("textBlockQuote-border", p.focus),
            ("textSeparator-foreground", p.rule),
            ("editor-background", p.bg),
            ("editor-foreground", p.editor_fg),
            ("editor-selectionBackground", p.select),
            ("editor-inactiveSelectionBackground", p.inactive_selection),
            ("editorWidget-background", p.quick_bg),
            ("editorWidget-border", p.surface_edge),
            ("editorError-foreground", p.red),
            ("editorWarning-foreground", p.orange),
            ("editorInfo-foreground", p.link),
            ("editorLineNumber-foreground", p.line_number),
            ("editorLineNumber-activeForeground", p.active_number),
            ("editorCursor-foreground", p.cursor),
            ("editor-lineHighlightBackground", p.current_line),
            ("editor-findMatchBackground", p.find_match),
            ("editor-wordHighlightBackground", p.word_highlight),
            ("editorGroupHeader-tabsBackground", p.tab_inactive),
            ("tab-activeForeground", p.tab_fg),
            ("tab-inactiveForeground", p.tab_inactive_fg),
            ("button-background", p.blue),
            ("button-foreground", p.button_fg),
            ("button-hoverBackground", p.button_hover),
            ("button-secondaryBackground", p.hover),
            ("button-secondaryForeground", p.text),
            ("button-secondaryHoverBackground", p.select),
            ("input-background", p.input_bg),
            ("input-foreground", p.input_fg),
            ("input-border", p.input_edge),
            ("input-placeholderForeground", p.dim),
            ("checkbox-background", p.input_bg),
            ("checkbox-border", p.input_edge),
            ("checkbox-foreground", p.input_fg),
            ("dropdown-background", p.input_bg),
            ("dropdown-foreground", p.input_fg),
            ("dropdown-border", p.input_edge),
            ("list-hoverBackground", p.hover),
            ("list-activeSelectionForeground", p.list_selected),
            ("list-activeSelectionBackground", p.select),
            ("list-highlightForeground", p.link),
            ("list-focusOutline", p.focus),
            ("list-inactiveSelectionBackground", p.inactive_selection),
            ("toolbar-hoverBackground", p.hover),
            ("panel-background", p.panel),
            ("panel-border", p.rule),
            ("sideBar-background", p.panel),
            ("sideBar-foreground", p.text),
            ("sideBar-border", p.surface_edge),
            ("statusBar-background", p.status_bg),
            ("statusBar-foreground", p.status_fg),
            ("badge-foreground", p.button_fg),
            ("badge-background", p.blue),
            ("scrollbarSlider-background", p.scrollbar),
            ("scrollbarSlider-hoverBackground", p.scrollbar_hover),
            ("scrollbarSlider-activeBackground", p.scrollbar_hover),
            ("terminal-background", p.terminal_bg),
            ("terminal-foreground", p.terminal_fg),
            ("diffEditor-insertedTextBackground", p.diff_added_text),
            ("diffEditor-removedTextBackground", p.diff_removed_text),
            ("gitDecoration-addedResourceForeground", p.green),
            ("gitDecoration-modifiedResourceForeground", p.orange),
            ("gitDecoration-deletedResourceForeground", p.red),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), Value::String(css(value))))
        .collect::<serde_json::Map<_, _>>();
        json!({"kind":self.extension_theme_kind(),"name":self.theme_name(),"size":self.prefs.size,"motion":self.prefs.motion,"colors":colors})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_theme_exposes_presentation_only_and_tracks_real_color_scheme() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![], None);
        app.prefs.auto_detect_color_scheme = false;
        app.prefs.color_theme = "Dark 2026".to_owned();
        app.sync_theme(&ctx);
        let before = app.extension_theme_key();
        let dark = app.extension_theme();
        assert_eq!(dark["kind"], 2);
        assert!(dark["colors"].as_object().unwrap().len() > 60);
        assert_eq!(dark["colors"]["editor-background"], css(colors().bg));
        app.prefs.color_theme = "Light 2026".to_owned();
        app.prefs.motion = false;
        app.sync_theme(&ctx);
        let light = app.extension_theme();
        assert_eq!(light["kind"], 1);
        assert_eq!(light["motion"], false);
        assert_ne!(
            light["colors"]["editor-background"],
            dark["colors"]["editor-background"]
        );
        assert_ne!(app.extension_theme_key(), before);
        assert_eq!(light.as_object().unwrap().len(), 5);
    }
}
