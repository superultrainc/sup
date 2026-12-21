(() => {
  // Runs in <head> before body/CSS/images parse so sup:// dispatches on tick 0 (<1ms).
  const params = new URLSearchParams(window.location.search);
  const owner = (params.get("owner") || "").trim();
  const repo = (params.get("repo") || "").trim();
  const num = (params.get("num") || "").trim();
  const rawTab = (params.get("tab") || "").trim().toLowerCase();

  if (!owner || !repo || !/^[1-9]\d*$/.test(num)) {
    window.location.replace("https://github.com");
    return;
  }

  const tab =
    rawTab === "changes"
      ? "files"
      : rawTab === "files" || rawTab === "commits" || rawTab === "checks"
      ? rawTab
      : "";
  const tabSuffix = tab ? `/${tab}` : "";
  const supUrl = `sup://github.com/${owner}/${repo}/pull/${num}${tabSuffix}`;
  const webUrl = `https://github.com/${owner}/${repo}/pull/${num}${tabSuffix}?sup_web=1`;

  let closed = false;
  let closeDisarmed = false;
  let cleanupListeners = null;

  const sendClose = () => {
    if (closed || closeDisarmed) return;
    closed = true;
    if (cleanupListeners) {
      cleanupListeners();
      cleanupListeners = null;
    }
    try {
      chrome.storage.local.set({ hasOpenedSupOnce: true });
      chrome.runtime.sendMessage({ type: "close-stub-tab" });
    } catch {
      // Ignore if extension context invalidated.
    }
  };

  // Close at 0ms the instant macOS hands focus from the browser to Sup.
  const onBlur = () => sendClose();
  const onVisibility = () => {
    if (document.hidden) sendClose();
  };
  const armTimer = setTimeout(() => {
    if (cleanupListeners) cleanupListeners();
  }, 15000);
  cleanupListeners = () => {
    clearTimeout(armTimer);
    window.removeEventListener("blur", onBlur);
    document.removeEventListener("visibilitychange", onVisibility);
  };
  window.addEventListener("blur", onBlur, { once: true });
  document.addEventListener("visibilitychange", onVisibility);

  // Dispatch sup:// immediately before waiting on storage or DOM.
  window.location.replace(supUrl);

  // Check autoCloseTab + multi-monitor fallback in parallel.
  let autoClose = true;
  let fallbackArmed = false;
  const maybeCloseFallback = () => {
    if (autoClose && fallbackArmed && !closed && !closeDisarmed) {
      setTimeout(sendClose, 120);
    }
  };
  chrome.storage.sync.get({ autoCloseTab: true }, (items) => {
    if (items && items.autoCloseTab === false) {
      autoClose = false;
      closeDisarmed = true;
      if (cleanupListeners) cleanupListeners();
      return;
    }
    maybeCloseFallback();
  });
  chrome.storage.local.get({ hasOpenedSupOnce: false }, (local) => {
    if (local?.hasOpenedSupOnce) {
      fallbackArmed = true;
      maybeCloseFallback();
    }
  });

  // Only build fallback UI if the tab stays open >1.5s (e.g. first-time prompt or Sup not installed).
  setTimeout(() => {
    if (closed || !document.body) return;
    document.title = `${owner}/${repo} #${num} — Sup`;
    const style = document.createElement("style");
    style.textContent = `
      :root{color-scheme:light dark;--bg:#f6f6f7;--fg:#18181b;--muted:#71717a;--border:rgba(0,0,0,.08);--surface:#fff;--accent:#2563eb}
      @media(prefers-color-scheme:dark){:root{--bg:#111214;--fg:#f4f4f5;--muted:#a1a1aa;--border:rgba(255,255,255,.09);--surface:#18191d;--accent:#3b82f6}}
      html,body{margin:0;height:100%;background:var(--bg);color:var(--fg);font-family:-apple-system,BlinkMacSystemFont,sans-serif;display:flex;align-items:center;justify-content:center}
      .card{display:flex;flex-direction:column;align-items:center;gap:12px;padding:24px 28px;border-radius:16px;background:var(--surface);border:1px solid var(--border);text-align:center;max-width:340px}
      .icon{width:44px;height:44px;border-radius:10px}.title{font-size:14px;font-weight:600}.sub{font-size:12.5px;color:var(--muted)}
      .actions{display:flex;gap:8px;margin-top:4px}.btn{padding:7px 13px;border-radius:8px;font-size:12.5px;font-weight:500;text-decoration:none;border:1px solid var(--border);color:var(--fg)}
      .btn.primary{border:none;background:var(--accent);color:#fff}
    `;
    document.head.appendChild(style);
    const card = document.createElement("main");
    card.className = "card";
    const img = document.createElement("img");
    img.src = "icons/icon-128.png";
    img.alt = "Sup";
    img.className = "icon";
    const title = document.createElement("div");
    title.className = "title";
    title.textContent = `Opening #${num} in Sup`;
    const sub = document.createElement("div");
    sub.className = "sub";
    sub.textContent = `${owner}/${repo}`;
    const actions = document.createElement("div");
    actions.className = "actions";
    const openSup = document.createElement("a");
    openSup.className = "btn primary";
    openSup.href = supUrl;
    openSup.textContent = "Open in Sup";
    const openWeb = document.createElement("a");
    openWeb.className = "btn";
    openWeb.href = webUrl;
    openWeb.textContent = "Open on GitHub";
    openWeb.addEventListener("click", () => {
      closeDisarmed = true;
      if (cleanupListeners) cleanupListeners();
    });
    actions.append(openSup, openWeb);
    card.append(img, title, sub, actions);
    document.body.appendChild(card);
  }, 1500);
})();
