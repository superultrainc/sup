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
