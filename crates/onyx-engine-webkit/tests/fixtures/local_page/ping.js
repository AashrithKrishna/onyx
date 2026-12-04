window.say = (m) => window.webkit.messageHandlers.onyx.postMessage(m);
addEventListener("load", () => window.say("main"));
