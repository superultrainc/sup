(() => {
  const DEFAULTS = {
    enabled: true,
    interceptInGitHub: false,
  };

  const BUTTON_ID = "sup-open-pr-btn";
  let lastSpaRedirectedUrl = null;

  function loadSettings() {
    return new Promise((resolve) => {
      try {
        chrome.storage.sync.get(DEFAULTS, (items) => {
          resolve({ ...DEFAULTS, ...(items || {}) });
        });
      } catch {
        resolve({ ...DEFAULTS });
      }
    });
  }

  function injectHeaderButton(parsed) {
    const existing = document.getElementById(BUTTON_ID);
    if (!parsed) {
      if (existing) existing.remove();
      return;
    }

    const actions =
      document.querySelector(".gh-header-actions") ||
      document.querySelector("[data-testid='issue-header-actions']");
    if (!actions) {
      return;
    }

    if (existing) {
      existing.href = parsed.supUrl;
      return;
    }

    const btn = document.createElement("a");
    btn.id = BUTTON_ID;
    btn.href = parsed.supUrl;
    btn.className = "Button--secondary Button--small Button";
    btn.style.marginRight = "4px";
    btn.textContent = "Open in Sup";
    btn.title = `Open PR #${parsed.number} in Sup`;
    actions.prepend(btn);
  }

  async function handlePage(isSpaNav) {
    const parsed = globalThis.SupLink?.parseGitHubPrUrl(window.location.href);
    if (!parsed) {
      injectHeaderButton(null);
      return;
    }

    // Opened via Sup's "Open in browser" (O): strip ?sup_web=1 cleanly and stay on GitHub.
    if (parsed.bypass) {
      try {
        window.history.replaceState(null, "", parsed.cleanUrl);
      } catch {
        // Ignore History API restrictions.
      }
      injectHeaderButton(parsed);
      return;
    }

    injectHeaderButton(parsed);

    // Main-frame external navigations are intercepted before network via declarativeNetRequest.
    // Here we only handle GitHub Turbo SPA clicks when the user opts into interceptInGitHub.
    if (!isSpaNav) {
      return;
    }
    const settings = await loadSettings();
    if (!settings.enabled || !settings.interceptInGitHub) {
      return;
    }
    if (lastSpaRedirectedUrl === parsed.supUrl) {
      return;
    }
    lastSpaRedirectedUrl = parsed.supUrl;
    window.location.href = parsed.supUrl;
  }

  // Kept in memory: a click can't wait for storage before it is cancelled.
  let settings = { ...DEFAULTS, enabled: false };
  void loadSettings().then((loaded) => {
    settings = loaded;
  });
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "sync") return;
    for (const key of Object.keys(DEFAULTS)) {
      if (changes[key]) settings[key] = changes[key].newValue ?? DEFAULTS[key];
    }
  });

  // GitHub loads a clicked PR into the page itself, so no redirect rule sees it. Take the click
  // before GitHub does; `turbo:load` below only comes once the whole PR page has loaded.
  window.addEventListener(
    "click",
    (e) => {
      if (!settings.enabled || !settings.interceptInGitHub) return;
      const link = e.composedPath().find((el) => el instanceof HTMLAnchorElement);
      const supUrl = globalThis.SupLink?.supUrlForClick(e, link, window.location.href);
      if (!supUrl) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      window.location.href = supUrl;
    },
    true
  );

  void handlePage(false);

  const onDomReady = () => {
    const parsed = globalThis.SupLink?.parseGitHubPrUrl(window.location.href);
    injectHeaderButton(parsed);
  };
  document.addEventListener("DOMContentLoaded", onDomReady);
  document.addEventListener("turbo:load", () => {
    void handlePage(true);
  });
  document.addEventListener("turbo:render", onDomReady);
  window.addEventListener("popstate", () => {
    void handlePage(true);
  });

  // Popup delegates "Open #N in Sup" here so it reuses github.com's protocol permission.
  chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (
      msg?.type === "open-in-sup" &&
      typeof msg.supUrl === "string" &&
      msg.supUrl.startsWith("sup://")
    ) {
      window.location.href = msg.supUrl;
      sendResponse({ ok: true });
    }
  });
})();
