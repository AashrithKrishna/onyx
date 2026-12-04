// Onyx content blocker: cosmetic runtime.
//
// Ported from Nook's nook-cosmetic.js (GPL-3.0). Applies the cosmetic rules from adblock-rust
// (MPL-2.0) that the compiled WKContentRuleList cannot express. Runs in the page world at
// document start, main frame only. window.__onyxCosmeticConfig is set synchronously just
// before this runs, by the same user script.
//
// Scope: plain hide selectors, plus procedural filters expressible as CSS. True procedural
// operators (:has-text, :upward, :matches-css) are skipped; they need a JS evaluator this build
// does not ship.
//
// Must never throw into the page.

(function () {
  if (window.__onyxCosmeticLoaded) return;
  window.__onyxCosmeticLoaded = true;

  // A procedural filter is CSS-expressible when every selector operator is a plain CSS
  // selector. Shape comes from adblock-rust's ProceduralOrActionFilter, serialised by serde
  // with external tagging: {"selector":[{"CssSelector":"..."}],"action":{"Style":"..."}}
  function proceduralToCss(filter) {
    if (!filter || !Array.isArray(filter.selector)) return null;
    var parts = [];
    for (var i = 0; i < filter.selector.length; i++) {
      var op = filter.selector[i];
      if (!op || typeof op.CssSelector !== 'string') return null;
      parts.push(op.CssSelector);
    }
    if (!parts.length) return null;
    var selector = parts.join('');
    var action = filter.action;
    if (!action) return selector + '{display:none !important;}';
    if (typeof action.Style === 'string') return selector + '{' + action.Style + '}';
    // Remove, RemoveAttr and the rest need DOM work, not CSS.
    return null;
  }

  function buildCss(config) {
    var chunks = [];
    var hide = config && config.hide;
    if (Array.isArray(hide)) {
      // One rule each: a selector WebKit rejects would void a comma-joined rule for all of them.
      for (var h = 0; h < hide.length; h++) chunks.push(hide[h] + '{display:none !important;}');
    }
    var procedural = config && config.extendedCss;
    if (Array.isArray(procedural)) {
      for (var i = 0; i < procedural.length; i++) {
        var css = proceduralToCss(procedural[i]);
        if (css) chunks.push(css);
      }
    }
    return chunks.join('\n');
  }

  function inject(css) {
    if (!css) return;
    try {
      var style = document.createElement('style');
      style.setAttribute('type', 'text/css');
      style.textContent = css;
      var parent = document.head || document.documentElement;
      if (parent) {
        parent.appendChild(style);
        return;
      }
      // documentElement can still be null at document start. Retry once the DOM exists.
      document.addEventListener('DOMContentLoaded', function () {
        try {
          (document.head || document.documentElement).appendChild(style);
        } catch (e) {}
      }, { once: true });
    } catch (e) {}
  }

  try {
    if (window.__onyxCosmeticConfig) inject(buildCss(window.__onyxCosmeticConfig));
  } catch (e) {}
})();
