// Click-to-load embeds. Runs at document start in the page's own world (it has to wrap the
// script src setter before a chat snippet uses it). Called with { test }.
(function (config) {
    if (window.__onyxFacades) return;
    window.__onyxFacades = true;

    const host = h => u => u.hostname === h || u.hostname.endsWith('.' + h);
    const FRAMES = [
        { name: 'YouTube', test: u => (host('youtube.com')(u) || host('youtube-nocookie.com')(u)) && u.pathname.startsWith('/embed/') },
        { name: 'Vimeo', test: u => u.hostname === 'player.vimeo.com' },
        { name: 'X post', test: u => /^(platform|syndication)\.(twitter|x)\.com$/.test(u.hostname) },
        { name: 'YouTube', test: u => config.test && u.pathname.startsWith('/embed/yt') },
    ];
    // Chat widgets arrive as a script that the snippet adds to the page.
    const CHAT = [
        { name: 'Intercom', test: u => u.hostname === 'widget.intercom.io' || u.hostname === 'js.intercomcdn.com' },
        { name: 'Drift', test: u => u.hostname === 'js.driftt.com' },
        { name: 'Zendesk', test: u => u.hostname === 'static.zdassets.com' },
        { name: 'HubSpot chat', test: u => u.hostname === 'js.usemessages.com' },
        { name: 'Chat', test: u => config.test && u.pathname === '/chat-widget.js' },
    ];
    const parse = s => { try { return new URL(s, location.href); } catch (e) { return null; } };

    const STYLE = `:host{display:block}.b{all:unset;box-sizing:border-box;cursor:pointer;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;width:100%;height:100%;min-height:120px;background:#1c1c1e;color:#f2f2f7;font:14px -apple-system,system-ui,sans-serif;border-radius:8px}.b:focus-visible{outline:2px solid #5ac8fa}.p{width:44px;height:44px;border-radius:50%;background:#ffffff26;display:flex;align-items:center;justify-content:center}.p:after{content:"";border-left:14px solid #f2f2f7;border-top:9px solid transparent;border-bottom:9px solid transparent;margin-left:4px}small{opacity:.7}`;

    function placeholder(label, frame, onclick) {
        const el = document.createElement('div');
        el.setAttribute('data-onyx-facade', label);
        if (frame) {
            el.className = frame.className;
            el.style.cssText = frame.getAttribute('style') || '';
            const dim = (attr, prop) => {
                const v = frame.getAttribute(attr);
                if (v && !el.style[prop]) el.style[prop] = /^\d+$/.test(v) ? v + 'px' : v;
            };
            dim('width', 'width');
            dim('height', 'height');
            if (!el.style.height) { el.style.aspectRatio = '16 / 9'; if (!el.style.width) el.style.width = '100%'; }
            el.style.display = el.style.display || 'block';
        }
        const root = el.attachShadow({ mode: config.test ? 'open' : 'closed' });
        const s = document.createElement('style');
        s.textContent = STYLE;
        const b = document.createElement('button');
        b.className = 'b';
        b.setAttribute('aria-label', 'Load ' + label);
        b.innerHTML = '<span class="p"></span><span></span><small>Click to load</small>';
        b.children[1].textContent = label;
        b.addEventListener('click', e => { if (e.isTrusted || config.test) onclick(el); });
        root.append(s, b);
        return el;
    }

    // The site is answering a click (its own "Watch" or "Chat with us" button): the person
    // already asked for it, so a second click would be in the way.
    const asked = () => !config.test && !!(navigator.userActivation && navigator.userActivation.isActive);

    // The frame stays where the site put it (frameworks that remove or look it up still find it),
    // hidden and without its address until the placeholder after it is clicked.
    function faceFrame(f) {
        if (f.__onyx) return follow(f); // back where the site took it from
        if (!f.isConnected || asked()) return;
        const src = f.getAttribute('src');
        const u = src && parse(src);
        if (!u || u.origin === location.origin || !/^https?:$/.test(u.protocol)) return;
        const p = FRAMES.find(p => p.test(u));
        // A player the site drives itself would wait for it forever.
        if (!p || u.searchParams.has('enablejsapi')) return;
        const css = f.getAttribute('style');
        const show = () => {
            watch.disconnect();
            f.__onyx.remove();
            if (css === null) f.removeAttribute('style'); else f.setAttribute('style', css);
            if (!f.getAttribute('src')) f.setAttribute('src', src);
        };
        f.__onyx = placeholder(p.name + ' video or post', f, show);
        f.removeAttribute('src');
        f.style.setProperty('display', 'none', 'important');
        f.after(f.__onyx);
        // The site gives the frame an address again: it wants it now.
        const watch = new MutationObserver(() => { if (f.getAttribute('src')) show(); });
        watch.observe(f, { attributes: true, attributeFilter: ['src'] });
    }

    // A placeholder goes where its frame goes.
    const follow = f => {
        if (!f.__onyx || f.getAttribute('src')) return;
        if (f.isConnected) f.after(f.__onyx); else f.__onyx.remove();
    };
    new MutationObserver(records => {
        for (const r of records) {
            for (const n of r.removedNodes) if (n.tagName === 'IFRAME') follow(n);
            for (const n of r.addedNodes) {
                if (n.nodeType !== 1) continue;
                if (n.tagName === 'IFRAME') faceFrame(n);
                else if (n.firstElementChild) n.querySelectorAll('iframe').forEach(faceFrame);
            }
        }
    }).observe(document, { childList: true, subtree: true });

    // Chat widgets: hold the script's address until the person asks for the chat.
    const held = [];
    let released = false, pill = null;
    const setAttr = Element.prototype.setAttribute;
    const desc = Object.getOwnPropertyDescriptor(HTMLScriptElement.prototype, 'src');
    function showPill() {
        if (pill || !held.length || !document.documentElement) return;
        const names = [...new Set(held.map(h => h.name))].join(', ');
        pill = placeholder(names + ' chat', null, () => {
            released = true;
            pill.remove();
            for (const h of held) setAttr.call(h.el, 'src', h.src);
        });
        pill.style.cssText = 'position:fixed;right:16px;bottom:16px;width:150px;height:56px;z-index:2147483647';
        document.documentElement.appendChild(pill);
    }
    function hold(el, v) {
        if (released || asked()) return false;
        const u = parse(String(v));
        const p = u && CHAT.find(p => p.test(u));
        if (!p) return false;
        const h = { el, src: String(v), name: p.name };
        held.push(h);
        // A site that waits for the script to load would never go on: it gets it.
        queueMicrotask(() => {
            if (!el.onload || !held.includes(h)) return;
            held.splice(held.indexOf(h), 1);
            setAttr.call(el, 'src', h.src);
            if (!held.length && pill) { pill.remove(); pill = null; }
        });
        if (document.documentElement) showPill();
        else addEventListener('DOMContentLoaded', showPill, { once: true });
        return true;
    }
    Object.defineProperty(HTMLScriptElement.prototype, 'src', {
        configurable: true, enumerable: true, get: desc.get,
        set(v) { if (!hold(this, v)) desc.set.call(this, v); },
    });
    Element.prototype.setAttribute = function setAttribute(n, v) {
        if (this instanceof HTMLScriptElement && String(n).toLowerCase() === 'src' && hold(this, v)) return;
        return setAttr.apply(this, arguments);
    };
})
