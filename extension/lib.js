(() => {
  const RESERVED_OWNERS = new Set([
    "settings",
    "notifications",
    "explore",
    "marketplace",
    "sponsors",
    "orgs",
    "enterprises",
    "login",
    "signup",
    "sessions",
    "features",
    "pricing",
    "topics",
    "collections",
    "search",
  ]);

  const TAB_MAP = new Map([
    ["files", "files"],
    ["changes", "files"],
    ["commits", "commits"],
    ["checks", "checks"],
  ]);

  function stripBypassParam(rawUrl) {
    try {
      const u = new URL(rawUrl);
      u.searchParams.delete("sup_web");
      if (u.hash === "#sup_web") {
        u.hash = "";
      }
      return u.toString();
    } catch {
      return rawUrl;
    }
  }

  /**
   * Parses a GitHub PR URL into a `sup://` deep link.
   * Returns `null` for non-PR pages (issues, code, settings, PR edit/conflicts, etc.).
   */
  function parseGitHubPrUrl(rawUrl) {
    let u;
    try {
      u = new URL(rawUrl);
    } catch {
      return null;
    }
    if (u.protocol !== "https:" && u.protocol !== "http:") {
      return null;
    }
    const host = u.hostname.toLowerCase();
    if (host !== "github.com" && host !== "www.github.com") {
      return null;
    }

    const parts = u.pathname.split("/").filter(Boolean);
    if (parts.length < 4) {
      return null;
    }

    const [owner, repo, kind, numStr, extra] = parts;
    if (RESERVED_OWNERS.has(owner.toLowerCase())) {
      return null;
    }
    if (kind.toLowerCase() !== "pull") {
      return null;
    }
    if (!/^[1-9]\d*$/.test(numStr)) {
      return null;
    }

    let tab = null;
    if (extra !== undefined) {
      tab = TAB_MAP.get(extra.toLowerCase()) || null;
      if (!tab) {
        // Subpaths like /pull/123/edit or /pull/123/conflicts belong in the browser.
        return null;
      }
    }

    const bypass = u.searchParams.get("sup_web") === "1" || u.hash === "#sup_web";
    const tabSuffix = tab ? `/${tab}` : "";
    const supUrl = `sup://github.com/${owner}/${repo}/pull/${numStr}${tabSuffix}`;

    return {
      owner,
      repo,
      number: Number(numStr),
      tab: tab || "conversation",
      supUrl,
      bypass,
      cleanUrl: stripBypassParam(rawUrl),
    };
  }

  /**
   * Returns true when a PR URL was opened from outside GitHub (Slack, Calendar, Mail,
   * Linear, Terminal, or a fresh tab) rather than clicked while already browsing GitHub.
   */
  function isExternalNavigation({ referrer = "", historyLength = 1 } = {}) {
    if (historyLength > 2) {
      return false;
    }
    if (!referrer) {
      return true;
    }
    try {
      const refHost = new URL(referrer).hostname.toLowerCase();
      return refHost !== "github.com" && refHost !== "www.github.com";
    } catch {
      return true;
    }
  }

  /** The `sup://` link for a plain click on another page's PR link, or `null` to leave it alone. */
  function supUrlForClick(event, link, pageUrl) {
    if (event.defaultPrevented || event.button !== 0) return null;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return null;
    if (!link || (link.target && link.target !== "_self") || link.hasAttribute("download")) {
      return null;
    }
    const parsed = parseGitHubPrUrl(link.href);
    if (!parsed || parsed.bypass) return null;
    // Links to a comment or line on the page already open.
    if (new URL(link.href).pathname === new URL(pageUrl).pathname) return null;
    return parsed.supUrl;
  }

  const api = {
    parseGitHubPrUrl,
    supUrlForClick,
    stripBypassParam,
    isExternalNavigation,
  };

  if (typeof globalThis !== "undefined") {
    globalThis.SupLink = api;
  }
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  }
})();
