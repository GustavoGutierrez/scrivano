import { BASE_PATH } from "./site";

/**
 * Root redirect: the visitor's saved choice wins, then the first Spanish or English entry
 * in the browser languages; anything else falls back to Spanish (the default locale).
 */
export const LOCALE_REDIRECT_SCRIPT = `(function(){var l;try{l=localStorage.getItem('locale')}catch(e){}if(l!=='es'&&l!=='en'){var n=navigator.languages&&navigator.languages.length?navigator.languages:[navigator.language||''];l='es';for(var i=0;i<n.length;i++){var c=String(n[i]).toLowerCase().slice(0,2);if(c==='es'||c==='en'){l=c;break}}}location.replace('${BASE_PATH}/'+l+'/'+location.hash)})();`;
