(() => {
  const DEFAULTS = {
    enabled: true,
    autoCloseTab: true,
    interceptInGitHub: false,
  };

  const BUTTON_ID = "sup-open-pr-btn";
  const TOAST_ID = "sup-redirect-toast";
  const CLOSE_ARM_MS = 15000;

  let lastRedirectedUrl = null;
  let cancelAutoClose = null;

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

  function disarmAutoClose() {
    if (cancelAutoClose) {
      cancelAutoClose();
      cancelAutoClose = null;
    }
  }

  function armAutoCloseOnFocusLoss() {
    disarmAutoClose();
    let armed = true;

    const triggerClose = () => {
      if (!armed) return;
      armed = false;
      cleanup();
      // Small grace delay so the OS finishes delivering the sup:// AppleEvent.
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
    cancelAutoClose = () => {
      armed = false;
      cleanup();
    };
  }

  function removeToast() {
    const el = document.getElementById(TOAST_ID);
    if (el) el.remove();
  }

  function showRedirectToast(parsed) {
    const mount = () => {
      removeToast();
      if (!document.body) return;
      const pill = document.createElement("div");
      pill.id = TOAST_ID;
      Object.assign(pill.style, {
        position: "fixed",
        right: "16px",
        bottom: "16px",
        zIndex: "2147483647",
        display: "flex",
        alignItems: "center",
        gap: "10px",
        padding: "8px 12px",
        borderRadius: "10px",
        background: "rgba(22, 23, 26, 0.94)",
        color: "#f4f4f5",
        border: "1px solid rgba(255, 255, 255, 0.12)",
        boxShadow: "0 8px 24px rgba(0, 0, 0, 0.32)",
        fontFamily: "-apple-system, BlinkMacSystemFont, sans-serif",
        fontSize: "12.5px",
        lineHeight: "1.2",
        backdropFilter: "blur(12px)",
      });

      const label = document.createElement("span");
      label.textContent = `Opened #${parsed.number} in Sup`;
      label.style.fontWeight = "500";

      const retry = document.createElement("a");
      retry.href = parsed.supUrl;
      retry.textContent = "Open again";
      Object.assign(retry.style, {
        color: "#60a5fa",
        textDecoration: "none",
        fontWeight: "500",
        cursor: "pointer",
      });

      const stay = document.createElement("button");
      stay.type = "button";
      stay.textContent = "Stay here";
      Object.assign(stay.style, {
        background: "transparent",
        border: "none",
        color: "#a1a1aa",
        cursor: "pointer",
        padding: "0",
        fontSize: "12px",
      });
      stay.addEventListener("click", () => {
        disarmAutoClose();
        removeToast();
      });

      pill.append(label, retry, stay);
      document.body.appendChild(pill);
    };

    if (document.body) {
      mount();
    } else {
      document.addEventListener("DOMContentLoaded", mount, { once: true });
    }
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

  async function handleNavigation(isInitialLoad) {
    const parsed = globalThis.SupLink?.parseGitHubPrUrl(window.location.href);
    if (!parsed) {
      disarmAutoClose();
      removeToast();
      injectHeaderButton(null);
      return;
    }

    // Opened via Sup's "Open in browser" (O): strip ?sup_web=1 cleanly and never redirect back.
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

    const settings = await loadSettings();
    if (!settings.enabled) {
      return;
    }

    const isExternal =
      isInitialLoad &&
      globalThis.SupLink.isExternalNavigation({
        referrer: document.referrer,
        historyLength: window.history.length,
      });

    if (!isExternal && !settings.interceptInGitHub) {
      return;
    }
    if (lastRedirectedUrl === parsed.supUrl) {
      return;
    }
    lastRedirectedUrl = parsed.supUrl;

    if (settings.autoCloseTab && isExternal) {
      armAutoCloseOnFocusLoss();
    }
    showRedirectToast(parsed);
    window.location.href = parsed.supUrl;
  }

  // Run immediately at document_start before GitHub finishes rendering.
  void handleNavigation(true);

  // Re-inject button and handle SPA navigations (GitHub Turbo).
  const onDomReady = () => {
    const parsed = globalThis.SupLink?.parseGitHubPrUrl(window.location.href);
    injectHeaderButton(parsed);
  };
  document.addEventListener("DOMContentLoaded", onDomReady);
  document.addEventListener("turbo:load", () => {
    void handleNavigation(false);
  });
  document.addEventListener("turbo:render", onDomReady);
  window.addEventListener("popstate", () => {
    void handleNavigation(false);
  });

  // Popup delegates "Open #N in Sup" here so it reuses github.com's protocol permission.
  chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (msg?.type === "open-in-sup" && typeof msg.supUrl === "string" && msg.supUrl.startsWith("sup://")) {
      window.location.href = msg.supUrl;
      sendResponse({ ok: true });
    }
  });
})();
