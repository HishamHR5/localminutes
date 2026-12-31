/**
 * The text color of each speaker name. Your own name uses the main text
 * color, a voice without a name uses the warn color, and all other names
 * use the secondary text color (design tokens only).
 */
export function speakerColors(speakers: readonly string[], me: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const s of speakers) {
    if (map.has(s)) continue;
    if (me && s.toLowerCase() === me.toLowerCase()) map.set(s, 'var(--lm-text)');
    else if (isUnknown(s)) map.set(s, 'var(--lm-warn-text)');
    else map.set(s, 'var(--lm-text-2)');
  }
  return map;
}

/** `mm:ss` or `h:mm:ss`. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const mm = String(Math.floor((s % 3600) / 60)).padStart(2, '0');
  const ss = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

export function isUnknown(name: string): boolean {
  return /^Unknown speaker \d+$/i.test(name);
}
