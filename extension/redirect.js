(() => {
  const DEFAULTS = { autoCloseTab: true };
  const CLOSE_ARM_MS = 15000;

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

  document.title = `${owner}/${repo} #${num} — Sup`;
  const titleEl = document.getElementById("title");
  const subEl = document.getElementById("sub");
  const openSupEl = document.getElementById("open-sup");
  const openWebEl = document.getElementById("open-web");
  const cardEl = document.getElementById("card");

  titleEl.textContent = `Opening #${num} in Sup`;
  subEl.textContent = `${owner}/${repo}`;
  openSupEl.href = supUrl;
  openWebEl.href = webUrl;

  let closeDisarmed = false;
  let cleanupAutoClose = null;
  let closed = false;

  const disarm = () => {
    closeDisarmed = true;
    if (cleanupAutoClose) {
      cleanupAutoClose();
      cleanupAutoClose = null;
    }
  };

  openWebEl.addEventListener("click", disarm);

  const sendClose = () => {
    if (closed || closeDisarmed) return;
    closed = true;
    if (cleanupAutoClose) {
      cleanupAutoClose();
      cleanupAutoClose = null;
    }
    try {
      chrome.storage.local.set({ hasOpenedSupOnce: true });
      chrome.runtime.sendMessage({ type: "close-stub-tab" });
    } catch {
      // Ignore if extension context invalidated.
    }
  };

  const armAutoClose = () => {
    const onBlur = () => setTimeout(sendClose, 60);
    const onVisibility = () => {
      if (document.hidden) setTimeout(sendClose, 60);
    };
    const timer = setTimeout(() => {
      cleanup();
    }, CLOSE_ARM_MS);
    const cleanup = () => {
      clearTimeout(timer);
      window.removeEventListener("blur", onBlur);
      document.removeEventListener("visibilitychange", onVisibility);
    };
    window.addEventListener("blur", onBlur, { once: true });
    document.addEventListener("visibilitychange", onVisibility);
    cleanupAutoClose = cleanup;
  };

  // Only show the fallback card if the tab stays open (e.g. first-time browser prompt or Sup not installed).
  setTimeout(() => {
    if (!closed) {
      cardEl.classList.add("visible");
    }
  }, 1500);

  chrome.storage.sync.get(DEFAULTS, (items) => {
    if (items && items.autoCloseTab === false) {
      disarm();
      return;
    }
    // After the user approves the one-time browser prompt, always close the stub tab promptly
    // even if Sup is on another monitor and blur doesn't fire.
    chrome.storage.local.get({ hasOpenedSupOnce: false }, (local) => {
      if (local?.hasOpenedSupOnce && !closeDisarmed) {
        setTimeout(sendClose, 350);
      }
    });
  });

  // Arm auto-close and dispatch sup:// immediately on tick 0 for zero delay.
  armAutoClose();
  window.location.href = supUrl;
})();
