/** Model families with a well-known product name. */
const FAMILIES: Record<string, string> = { qwen: 'Qwen', llama: 'Llama', gemma: 'Gemma' };

/**
 * A normal name for a summary model: `qwen3:8b` is "Qwen 3 8B". A model that
 * is not in the list keeps its technical name, because a guess can be wrong.
 */
export function modelTitle(name: string): string {
  if (/^nomic-embed-text(:|$)/.test(name)) return 'Nomic Embed Text';
  const m = /^([a-z]+)([\d.]+):([a-z]?\d+b)$/.exec(name);
  const family = m && FAMILIES[m[1]];
  // A file that the user added: the name without `.gguf`.
  if (/\.gguf$/i.test(name)) return name.slice(0, -5);
  return m && family ? `${family} ${m[2]} ${m[3].toUpperCase()}` : name;
}
