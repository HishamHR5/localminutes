/** A part of a text. `hit`: this part is one of the search words. */
export interface Part {
  text: string;
  hit: boolean;
}

const WORDS = /[\p{L}\p{N}]+/gu;

/** The same form for "Café", "cafe" and "CAFE", as in the word search. */
function plain(word: string): string {
  return word.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

/** Cuts a text at the search words. The word search finds full words only, so this marks full words only. */
export function highlight(text: string, query: string): Part[] {
  const wanted = new Set([...query.matchAll(WORDS)].map((m) => plain(m[0])));
  const parts: Part[] = [];
  let at = 0;
  for (const m of text.matchAll(WORDS)) {
    if (!wanted.has(plain(m[0]))) continue;
    if (m.index > at) parts.push({ text: text.slice(at, m.index), hit: false });
    parts.push({ text: m[0], hit: true });
    at = m.index + m[0].length;
  }
  if (at < text.length) parts.push({ text: text.slice(at), hit: false });
  return parts;
}
