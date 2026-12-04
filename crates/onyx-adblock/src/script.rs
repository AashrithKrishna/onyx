//! The main-frame user script that applies what the rule lists cannot: entity-scoped and
//! procedural hides, and uBO scriptlets. Ports Nook's `AdvancedRulesEngine.configUserScript`.

use crate::CosmeticEngine;
use url::Url;

/// The first line of every script `page_script` returns, so the web side can find its own.
pub const CONFIG_MARKER: &str = "// Onyx Content Blocker Config\n";

/// uBO scriptlet resources (copied from Nook). Pass to `CosmeticEngine::use_resources` after a
/// load or `deserialize`.
pub const SCRIPTLET_RESOURCES: &str = include_str!("../resources/scriptlets.json");

const RUNTIME: &str = include_str!("../resources/cosmetic.js");

/// The document-start script for `page`, or `None` when nothing applies to it.
pub fn page_script(engine: &CosmeticEngine, page: &Url) -> Option<String> {
    let hide = engine.selectors_for(page.as_str());
    let extended: Vec<serde_json::Value> = engine
        .procedural_for(page.as_str())
        .iter()
        .filter_map(|s| serde_json::from_str(s).ok())
        .collect();
    let scriptlets = engine.scriptlets_for(page.as_str());
    if hide.is_empty() && extended.is_empty() && scriptlets.is_none() {
        return None;
    }
    let config = serde_json::json!({ "hide": hide, "extendedCss": extended });
    // `<` can only occur inside JSON strings, where `\u003c` means the same thing; this keeps
    // a selector like `</script>` from ever reading as markup.
    let config = config.to_string().replace('<', "\\u003c");
    let mut source = format!("{CONFIG_MARKER}window.__onyxCosmeticConfig = {config};\n");
    if let Some(code) = scriptlets {
        // uBO's library reads a `scriptletGlobals` its own injector defines; the function keeps
        // helpers off `window`.
        source.push_str(&format!(
            "if(!window.__onyxScriptletsRan){{window.__onyxScriptletsRan=true;try {{ (function(){{ const scriptletGlobals = {{}};\n{code}\n}})() }} catch (e) {{}}}}\n"
        ));
    }
    source.push_str(RUNTIME);
    Some(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FilterList;

    fn engine(rules: &str) -> CosmeticEngine {
        let mut e = CosmeticEngine::from_lists(&[FilterList {
            name: "t".into(),
            text: rules.into(),
            trusted: false,
        }]);
        e.use_resources(SCRIPTLET_RESOURCES).unwrap();
        e
    }

    fn page() -> Url {
        Url::parse("https://www.example.com/a").unwrap()
    }

    fn config_json(script: &str) -> serde_json::Value {
        let start = script.find("window.__onyxCosmeticConfig = ").unwrap()
            + "window.__onyxCosmeticConfig = ".len();
        let end = start + script[start..].find(";\n").unwrap();
        serde_json::from_str(&script[start..end]).unwrap()
    }

    #[test]
    fn no_rules_means_no_script() {
        assert_eq!(page_script(&engine(""), &page()), None);
        assert_eq!(page_script(&engine("other.*##.ad\n"), &page()), None);
    }

    #[test]
    fn selectors_land_in_the_config_json() {
        let s = page_script(&engine("example.*##.ad-banner\n"), &page()).unwrap();
        assert_eq!(config_json(&s)["hide"][0], ".ad-banner");
    }

    #[test]
    fn scriptlets_are_wrapped_and_guarded() {
        let s = page_script(
            &engine("example.com##+js(set-constant, onyxTest, true)\n"),
            &page(),
        )
        .unwrap();
        assert!(s.contains("__onyxScriptletsRan"));
        assert!(s.contains("try { (function(){ const scriptletGlobals = {};"));
    }

    #[test]
    fn config_json_is_valid() {
        let s = page_script(
            &engine("example.*##.a\nexample.com##.b:has-text(Sponsored)\n"),
            &page(),
        )
        .unwrap();
        let v = config_json(&s);
        assert!(v["hide"].is_array());
        assert_eq!(v["extendedCss"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn script_starts_with_marker() {
        let s = page_script(&engine("example.*##.a\n"), &page()).unwrap();
        assert!(s.starts_with(CONFIG_MARKER));
        assert!(s.contains("__onyxCosmeticLoaded"));
    }

    #[test]
    fn scriptlet_resources_parse() {
        let mut e = CosmeticEngine::from_lists(&[]);
        assert!(e.use_resources(SCRIPTLET_RESOURCES).is_ok());
    }

    #[test]
    fn page_script_escapes_script_end_tags() {
        let s = page_script(&engine("example.*##a[title=\"</script>\"]\n"), &page()).unwrap();
        let start = s.find("window.__onyxCosmeticConfig").unwrap();
        let line = &s[start..start + s[start..].find('\n').unwrap()];
        assert!(!line.contains('<'), "{line}");
        assert!(line.contains("\\u003c/script>"));
        assert_eq!(config_json(&s)["hide"][0], "a[title=\"</script>\"]");
    }
}
