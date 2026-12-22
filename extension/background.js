const DEFAULTS = {
  enabled: true,
  autoCloseTab: true,
  interceptInGitHub: false,
};

const RULE_IDS = [1, 2, 3];

// Pure RE2 regexes used by Chrome declarativeNetRequest so PR navigations redirect
// before any HTTP request to github.com is even sent.
const PR_REGEX_FILTER =
  "^https://(?:www\\.)?github\\.com/([^/]+)/([^/]+)/pull/([1-9][0-9]*)(?:/(files|changes|commits|checks))?/?(?:\\?.*)?$";
const BYPASS_REGEX_FILTER = "[?&]sup_web=1(?:&|$)";
const RESERVED_OWNER_REGEX_FILTER =
  "^https://(?:www\\.)?github\\.com/(?:settings|notifications|explore|marketplace|sponsors|orgs|enterprises|login|signup|sessions|features|pricing|topics|collections|search)/";

function buildDynamicRules(settings, redirectBaseUrl) {
  if (!settings.enabled) {
    return [];
  }

  const redirectCondition = {
    regexFilter: PR_REGEX_FILTER,
    resourceTypes: ["main_frame"],
  };
  if (!settings.interceptInGitHub) {
    redirectCondition.excludedInitiatorDomains = ["github.com"];
  }

  return [
    {
      id: 1,
      priority: 1,
      action: {
        type: "redirect",
        redirect: {
          regexSubstitution: `${redirectBaseUrl}?owner=\\1&repo=\\2&num=\\3&tab=\\4`,
        },
      },
      condition: redirectCondition,
    },
    {
      id: 2,
      priority: 2,
      action: { type: "allow" },
      condition: {
        regexFilter: BYPASS_REGEX_FILTER,
        requestDomains: ["github.com"],
        resourceTypes: ["main_frame"],
      },
    },
    {
      id: 3,
      priority: 2,
      action: { type: "allow" },
      condition: {
        regexFilter: RESERVED_OWNER_REGEX_FILTER,
        resourceTypes: ["main_frame"],
      },
    },
  ];
}

function syncRules() {
  chrome.storage.sync.get(DEFAULTS, (items) => {
    const settings = { ...DEFAULTS, ...(items || {}) };
    const redirectBaseUrl = chrome.runtime.getURL("redirect.html");
    const addRules = buildDynamicRules(settings, redirectBaseUrl);
    chrome.declarativeNetRequest.updateDynamicRules(
      { removeRuleIds: RULE_IDS, addRules },
      () => {
        void chrome.runtime.lastError;
      }
    );
  });
}

chrome.runtime.onInstalled.addListener(syncRules);
chrome.runtime.onStartup.addListener(syncRules);
chrome.storage.onChanged.addListener((changes, area) => {
  if (area === "sync" && (changes.enabled || changes.interceptInGitHub)) {
    syncRules();
  }
});

// Ensure rules are installed immediately when the service worker wakes.
syncRules();

chrome.runtime.onMessage.addListener((msg, sender) => {
  if (!msg || msg.type !== "close-stub-tab") {
    return;
  }
  const tabId = sender?.tab?.id;
  const windowId = sender?.tab?.windowId;
  if (tabId == null || windowId == null) {
    return;
  }
  // Never close the user's only tab in a window.
  chrome.tabs.query({ windowId }, (tabs) => {
    if (chrome.runtime.lastError || !Array.isArray(tabs) || tabs.length <= 1) {
      return;
    }
    chrome.tabs.remove(tabId, () => {
      void chrome.runtime.lastError;
    });
  });
});
