// Gmail without Chat, Spaces and Meet. Page world, document start, mail.google.com only.
// Gmail's own setting (Settings > Chat and Meet) is what turns these off for good; this does
// the same on this Mac without being signed in to change it: it keeps Gmail from loading their
// frames and hides their panels and rail buttons.
(function (config) {
    if ((location.hostname !== 'mail.google.com' && !config.test) || window.__onyxGmailLighter) return;
    window.__onyxGmailLighter = true;
    const blocked = s => {
        let u;
        try { u = new URL(s, location.href); } catch (e) { return false; }
        if (config.test && u.pathname.startsWith('/chat-frame')) return true;
        return /^(chat|meet|hangouts|talkgadget)\.google\.com$/.test(u.hostname) ||
            (u.hostname === 'mail.google.com' && /^\/(chat|meet)(\/|$)/.test(u.pathname));
    };
    const desc = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'src');
    Object.defineProperty(HTMLIFrameElement.prototype, 'src', {
        configurable: true, enumerable: true, get: desc.get,
        set(v) { desc.set.call(this, blocked(v) ? 'about:blank' : v); },
    });
    const setAttr = Element.prototype.setAttribute;
    Element.prototype.setAttribute = function (n, v) {
        if (this instanceof HTMLIFrameElement && String(n).toLowerCase() === 'src' && blocked(String(v))) v = 'about:blank';
        return setAttr.call(this, n, v);
    };
    const style = document.createElement('style');
    // Rail buttons and the Meet and Chat sections of the left panel, by label.
    style.textContent = ['Chat', 'Spaces', 'Meet'].map(n =>
        `div[role="navigation"] [aria-label="${n}"], div[role="navigation"] [data-tooltip="${n}"], [role="complementary"][aria-label="${n}"], [aria-label="${n}"][role="region"]`
    ).join(',') + ' { display: none !important; }' +
        'iframe[src*="chat.google.com"], iframe[src*="meet.google.com"] { display: none !important; }';
    (document.head || document.documentElement).appendChild(style);
})
