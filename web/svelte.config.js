import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

const scopes = new Map();
function cssHash({ hash, css, filename }) {
  const key = "s" + hash(css).slice(-3);
  if (scopes.has(key) && scopes.get(key) !== filename) throw Error(`Duplicate CSS scope for ${filename} and ${scopes.get(key)}`);
  scopes.set(key, filename);
  return key;
}

export default { preprocess: vitePreprocess(), compilerOptions: { cssHash } };
