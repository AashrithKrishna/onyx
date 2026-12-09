// The body of the app's "use a strong password" call (an async function body). Arguments:
// expected, nonce, password, allowCross. Runs in the isolated world of ONE frame.
const st = globalThis.__onyxPw;
if (!st || !st.fillNew) return { ok: false, reason: "no_script" };
if (location.origin === "null" || location.origin !== expected) return { ok: false, reason: "origin" };
if (st.nonce !== nonce) return { ok: false, reason: "nonce" };
return st.fillNew(password, allowCross);
