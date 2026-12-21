const DEFAULTS = {
  enabled: true,
  autoCloseTab: true,
  interceptInGitHub: false,
};

const optEnabled = document.getElementById("opt-enabled");
const optAutoClose = document.getElementById("opt-autoclose");
const optInGitHub = document.getElementById("opt-ingithub");
const statusBadge = document.getElementById("status-badge");
const openCurrentBtn = document.getElementById("open-current");

function syncUi(state) {
  optEnabled.checked = Boolean(state.enabled);
  optAutoClose.checked = Boolean(state.autoCloseTab);
  optInGitHub.checked = Boolean(state.interceptInGitHub);

  statusBadge.textContent = state.enabled ? "Active" : "Paused";
  statusBadge.classList.toggle("paused", !state.enabled);

  optAutoClose.closest(".row").classList.toggle("disabled", !state.enabled);
  optInGitHub.closest(".row").classList.toggle("disabled", !state.enabled);
}

function save() {
  const next = {
    enabled: optEnabled.checked,
    autoCloseTab: optAutoClose.checked,
    interceptInGitHub: optInGitHub.checked,
  };
  chrome.storage.sync.set(next);
  syncUi(next);
}

chrome.storage.sync.get(DEFAULTS, (items) => {
  syncUi({ ...DEFAULTS, ...(items || {}) });
});

optEnabled.addEventListener("change", save);
optAutoClose.addEventListener("change", save);
optInGitHub.addEventListener("change", save);

chrome.tabs.query({ active: true, currentWindow: true }, (tabs) => {
  const tab = tabs && tabs[0];
  if (!tab?.url) return;
  const parsed = globalThis.SupLink?.parseGitHubPrUrl(tab.url);
  if (!parsed) return;

  openCurrentBtn.hidden = false;
  openCurrentBtn.textContent = `Open #${parsed.number} in Sup`;
  openCurrentBtn.addEventListener("click", () => {
    chrome.tabs.sendMessage(
      tab.id,
      { type: "open-in-sup", supUrl: parsed.supUrl },
      () => {
        if (chrome.runtime.lastError) {
          window.open(parsed.supUrl, "_blank");
        }
        window.close();
      }
    );
  });
});
