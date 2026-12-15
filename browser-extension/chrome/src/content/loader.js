// Content scripts cannot be ES modules, so this classic script imports the module from
// the extension package (listed in web_accessible_resources for meet.google.com only).
(async () => {
  try {
    await import(chrome.runtime.getURL('src/content/main.js'));
  } catch (error) {
    console.warn('[Scrivano] content script failed to load', error);
  }
})();
