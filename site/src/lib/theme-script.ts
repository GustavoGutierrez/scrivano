/** localStorage key for the visitor's theme choice ("light" | "dark"; absent = system). */
export const THEME_STORAGE_KEY = "theme";

/** Event the theme toggle dispatches on `window` after changing `data-theme-pref`. */
export const THEME_CHANGE_EVENT = "scrivano:themechange";

export type ThemePref = "light" | "dark" | "system";

/**
 * Runs before first paint and owns the theme state on <html>:
 * - `data-theme-pref`: the choice ("light" | "dark" | "system");
 * - `data-theme`: the theme actually shown;
 * - `data-theme-next`: what the toggle switches to (drives its icon and label).
 * It keeps following the system while the choice is "system", re-applies when the toggle
 * announces a change, and syncs other open tabs through the `storage` event.
 */
export const THEME_SCRIPT = `(function(){try{var d=document.documentElement,m=matchMedia('(prefers-color-scheme: dark)'),k='${THEME_STORAGE_KEY}';function r(){try{var t=localStorage.getItem(k);return t==='light'||t==='dark'?t:'system'}catch(e){return d.dataset.themePref||'system'}}function a(p){var s=m.matches?'dark':'light',o=function(x){return x==='dark'?'light':'dark'};d.dataset.themePref=p;d.dataset.theme=p==='system'?s:p;d.dataset.themeNext=p==='system'?o(s):p===s?o(p):'system'}a(r());m.addEventListener('change',function(){a(d.dataset.themePref||'system')});addEventListener('${THEME_CHANGE_EVENT}',function(){a(d.dataset.themePref||'system')});addEventListener('storage',function(e){if(e.key===k||e.key===null)a(r())})}catch(e){}})();`;
