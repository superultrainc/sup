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

  const disarm = () => {
    closeDisarmed = true;
    if (cleanupAutoClose) {
      cleanupAutoClose();
      cleanupAutoClose = null;
    }
  };

  openWebEl.addEventListener("click", disarm);

  const armAutoClose = () => {
    let armed = true;
    const triggerClose = () => {
      if (!armed || closeDisarmed) return;
      armed = false;
      cleanup();
      setTimeout(() => {
        try {
          chrome.runtime.sendMessage({ type: "close-stub-tab" });
        } catch {
          // Ignore if extension context invalidated.
        }
      }, 150);
    };
    const onBlur = () => triggerClose();
    const onVisibility = () => {
      if (document.hidden) triggerClose();
    };
    const timer = setTimeout(() => {
      armed = false;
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

  // Delay showing the fallback card so fast handoffs close without visual flicker.
  setTimeout(() => {
    cardEl.classList.add("visible");
  }, 350);

  chrome.storage.sync.get(DEFAULTS, (items) => {
    if (items && items.autoCloseTab === false) {
      disarm();
    }
  });
  // Arm auto-close and dispatch sup:// immediately on tick 0 for zero delay.
  armAutoClose();
  window.location.href = supUrl;
})();
