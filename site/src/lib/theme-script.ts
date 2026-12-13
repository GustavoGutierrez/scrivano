/**
 * Runs before first paint: applies the stored theme, otherwise the system one, and keeps
 * following the system while the visitor has not chosen.
 */
export const THEME_SCRIPT = `(function(){try{var d=document.documentElement,m=matchMedia('(prefers-color-scheme: dark)');function a(){var t=localStorage.getItem('theme');d.dataset.theme=t==='light'||t==='dark'?t:(m.matches?'dark':'light')}a();m.addEventListener('change',a)}catch(e){}})();`;
