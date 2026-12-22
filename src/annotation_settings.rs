//! Settings shared by native language adapters, extension providers and the
//! renderer. Editor defaults follow VS Code's editorOptions.ts. TypeScript's
//! more specific inlay and CodeLens providers are independently opt-in.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Display {
    #[default]
    On,
    Off,
    OnUnlessPressed,
    OffUnlessPressed,
}
impl Display {
    pub fn enabled(self, pressed: bool) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
            Self::OnUnlessPressed => !pressed,
            Self::OffUnlessPressed => pressed,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Names {
    #[default]
    None,
    Literals,
    All,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TsHints {
    names: Names,
    parameters: bool,
    returns: bool,
    variables: bool,
    properties: bool,
    enums: bool,
    redundant_variables: bool,
    redundant_names: bool,
}
impl TsHints {
    pub fn active(self) -> bool {
        self.names != Names::None
            || self.parameters
            || self.variables
            || self.properties
            || self.returns
            || self.enums
    }
    pub fn preset() -> Self {
        Self {
            names: Names::Literals,
            parameters: true,
            variables: true,
            properties: true,
            returns: true,
            enums: true,
            ..Default::default()
        }
    }
    pub fn preferences(self) -> Value {
        json!({
            "includeInlayParameterNameHints": self.names,
            "includeInlayParameterNameHintsWhenArgumentMatchesName": self.redundant_names,
            "includeInlayFunctionParameterTypeHints": self.parameters,
            "includeInlayVariableTypeHints": self.variables,
            "includeInlayVariableTypeHintsWhenTypeMatchesName": self.redundant_variables,
            "includeInlayPropertyDeclarationTypeHints": self.properties,
            "includeInlayFunctionLikeReturnTypeHints": self.returns,
            "includeInlayEnumMemberValueHints": self.enums,
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TsLenses {
    pub references: bool,
    pub implementations: bool,
    pub all_functions: bool,
}
impl TsLenses {
    pub fn active(self) -> bool {
        self.references || self.implementations
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub inlay: Display,
    pub inlay_font_size: u8,
    pub inlay_padding: bool,
    pub inlay_maximum: u16,
    pub lenses: bool,
    pub lens_font_size: u8,
    pub inline: bool,
    pub inline_delay_ms: u16,
    pub ts_hints: TsHints,
    pub ts_lenses: TsLenses,
    pub js_hints: TsHints,
    pub js_lenses: TsLenses,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            inlay: Display::On,
            inlay_font_size: 0,
            inlay_padding: false,
            inlay_maximum: 43,
            lenses: true,
            lens_font_size: 0,
            inline: true,
            inline_delay_ms: 0,
            ts_hints: TsHints::default(),
            ts_lenses: TsLenses::default(),
            js_hints: TsHints::default(),
            js_lenses: TsLenses::default(),
        }
    }
}
impl Settings {
    pub fn language(&self, ext: &str) -> (TsHints, TsLenses) {
        if matches!(ext, "js" | "jsx" | "mjs" | "cjs") {
            (self.js_hints, self.js_lenses)
        } else {
            (self.ts_hints, self.ts_lenses)
        }
    }

    pub fn import(&mut self, obj: &Map<String, Value>) -> usize {
        let mut count = 0;
        let setting = |name: &str| {
            obj.get(name).or_else(|| {
                let (group, field) = name.rsplit_once('.')?;
                obj.get(group)?.get(field)
            })
        };
        if let Some(value) = setting("editor.inlayHints.enabled").and_then(|v| match v {
            Value::Bool(true) => Some(Display::On),
            Value::Bool(false) => Some(Display::Off),
            _ => serde_json::from_value::<Display>(v.clone()).ok(),
        }) {
            self.inlay = value;
            count += 1;
        }
        for (key, field) in [
            ("editor.codeLens", &mut self.lenses),
            ("editor.inlayHints.padding", &mut self.inlay_padding),
            ("editor.inlineSuggest.enabled", &mut self.inline),
        ] {
            if let Some(value) = setting(key).and_then(Value::as_bool) {
                *field = value;
                count += 1;
            }
        }
        for (key, field) in [
            ("editor.codeLensFontSize", &mut self.lens_font_size),
            ("editor.inlayHints.fontSize", &mut self.inlay_font_size),
        ] {
            if let Some(value) = setting(key).and_then(Value::as_u64) {
                *field = value.min(96) as u8;
                count += 1;
            }
        }
        for (key, field) in [
            ("editor.inlayHints.maximumLength", &mut self.inlay_maximum),
            (
                "editor.inlineSuggest.minShowDelay",
                &mut self.inline_delay_ms,
            ),
        ] {
            if let Some(value) = setting(key).and_then(Value::as_u64) {
                *field = value.min(4096) as u16;
                count += 1;
            }
        }
        // Current unified settings override legacy language-specific keys.
        for (name, hints, lenses) in [
            ("typescript", &mut self.ts_hints, &mut self.ts_lenses),
            ("javascript", &mut self.js_hints, &mut self.js_lenses),
        ] {
            let language = |key: &str| {
                setting(&format!("js/ts.{key}"))
                    .map(|v| (v, usize::from(name == "typescript")))
                    .or_else(|| setting(&format!("{name}.{key}")).map(|v| (v, 1)))
            };
            if let Some((v, imported)) = language("inlayHints.parameterNames.enabled")
                && let Ok(value) = serde_json::from_value(v.clone())
            {
                hints.names = value;
                count += imported;
            }
            for (key, field, invert) in [
                (
                    "inlayHints.parameterTypes.enabled",
                    &mut hints.parameters,
                    false,
                ),
                (
                    "inlayHints.variableTypes.enabled",
                    &mut hints.variables,
                    false,
                ),
                (
                    "inlayHints.functionLikeReturnTypes.enabled",
                    &mut hints.returns,
                    false,
                ),
                (
                    "inlayHints.propertyDeclarationTypes.enabled",
                    &mut hints.properties,
                    false,
                ),
                (
                    "inlayHints.enumMemberValues.enabled",
                    &mut hints.enums,
                    false,
                ),
                (
                    "inlayHints.parameterNames.suppressWhenArgumentMatchesName",
                    &mut hints.redundant_names,
                    true,
                ),
                (
                    "inlayHints.variableTypes.suppressWhenTypeMatchesName",
                    &mut hints.redundant_variables,
                    true,
                ),
                ("referencesCodeLens.enabled", &mut lenses.references, false),
                (
                    "referencesCodeLens.showOnAllFunctions",
                    &mut lenses.all_functions,
                    false,
                ),
                (
                    "implementationsCodeLens.enabled",
                    &mut lenses.implementations,
                    false,
                ),
            ] {
                if let Some((v, imported)) = language(key)
                    && let Some(value) = v.as_bool()
                {
                    *field = value ^ invert;
                    count += imported;
                }
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_settings_count_once_and_override_legacy_language_values() {
        let mut p = Settings::default();
        let values = json!({
            "js/ts.referencesCodeLens.enabled": true,
            "js/ts.inlayHints.parameterNames.enabled":"all",
            "typescript.referencesCodeLens.enabled": false,
            "javascript.inlayHints.parameterNames.enabled":"none"
        });
        assert_eq!(p.import(values.as_object().unwrap()), 2);
        for ext in ["ts", "js"] {
            let (hints, lenses) = p.language(ext);
            assert!(lenses.references);
            assert_eq!(hints.preferences()["includeInlayParameterNameHints"], "all");
        }
    }

    #[test]
    fn hints_and_lenses_follow_language_and_hold_modifiers() {
        let mut p = Settings::default();
        assert!(!p.ts_hints.active() && !p.ts_lenses.active());
        let values = json!({
            "editor.inlayHints":{"enabled":"offUnlessPressed","maximumLength":30},
            "typescript.inlayHints.parameterNames.enabled":"all",
            "typescript.inlayHints.parameterNames.suppressWhenArgumentMatchesName":false,
            "javascript.inlayHints.variableTypes.enabled":true,
            "typescript.referencesCodeLens.enabled":true,
            "editor.inlineSuggest.enabled":false,
        });
        assert_eq!(p.import(values.as_object().unwrap()), 7);
        assert!(p.inlay.enabled(true) && !p.inlay.enabled(false));
        assert_eq!(p.inlay_maximum, 30);
        assert_eq!(
            p.ts_hints.preferences()["includeInlayParameterNameHints"],
            "all"
        );
        assert_eq!(
            p.ts_hints.preferences()["includeInlayParameterNameHintsWhenArgumentMatchesName"],
            true
        );
        assert!(p.language("tsx").1.references && !p.language("jsx").1.references);
        assert!(!p.ts_hints.variables && p.js_hints.variables && !p.inline);
    }
}
