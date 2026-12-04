// Runs inside the srcdoc iframe: same origin, not the main frame.
window.parent.frameRan = true;
window.webkit.messageHandlers.onyx.postMessage("frame");
