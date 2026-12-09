// The body of the app's fill call (an async function body). Arguments: expected, nonce,
// username, password, allowCross. Runs in the isolated world of ONE frame.
const st = globalThis.__onyxPw;
if (!st || !st.fill) return { ok: false, reason: "no_script" };
if (location.origin === "null" || location.origin !== expected) return { ok: false, reason: "origin" };
if (st.nonce !== nonce) return { ok: false, reason: "nonce" };
return st.fill(username, password, allowCross);
