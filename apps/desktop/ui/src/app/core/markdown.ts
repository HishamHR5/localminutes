/**
 * A small reader for the Markdown that the app writes (summary block,
 * answers). It gives data, not HTML, so the templates render it safely.
 */

export type Inline =
  | { kind: 'text'; text: string; strong: boolean }
  /** `[[note#^t-0005|00:20]]`: a time in a transcript. */
  | { kind: 'time'; label: string; note: string; block: string; strong: boolean }
  /** `[[Name]]` or `[[note|label]]`: a link to a note (person or meeting). */
  | { kind: 'link'; label: string; note: string; strong: boolean };

export type Block =
  | { kind: 'heading'; level: 2 | 3; content: Inline[] }
  | { kind: 'item'; checked: boolean | null; content: Inline[] }
  | { kind: 'para'; content: Inline[] };

const LINK = /\[\[([^\]|#]+)(?:#\^?([^\]|]+))?(?:\|([^\]]+))?\]\]/g;

/** Splits one line into text, links and times. `**` toggles strong text. */
export function parseInline(line: string): Inline[] {
  const out: Inline[] = [];
  let strong = false;
  for (const [i, part] of line.split('**').entries()) {
    if (i > 0) strong = !strong;
    let last = 0;
    for (const m of part.matchAll(LINK)) {
      if (m.index > last) out.push({ kind: 'text', text: part.slice(last, m.index), strong });
      const [, note, anchor, label] = m;
      if (anchor?.startsWith('t-')) {
        out.push({ kind: 'time', label: label ?? anchor, note: note.trim(), block: anchor, strong });
      } else {
        out.push({ kind: 'link', label: label ?? note.trim(), note: note.trim(), strong });
      }
      last = m.index + m[0].length;
    }
    if (last < part.length) out.push({ kind: 'text', text: part.slice(last), strong });
  }
  // "(00:20)" shows as a time button: the brackets are not necessary.
  for (let i = 0; i < out.length; i++) {
    const prev = out[i - 1];
    const next = out[i + 1];
    if (out[i].kind === 'time' && prev?.kind === 'text' && next?.kind === 'text' && prev.text.endsWith('(') && next.text.startsWith(')')) {
      prev.text = prev.text.slice(0, -1).trimEnd() + ' ';
      next.text = next.text.slice(1);
    }
  }
  return out.filter((t) => t.kind !== 'text' || t.text.length > 0);
}

/** Block ids such as `^lm-ai-001` at the end of a line are for Obsidian only. */
function stripBlockId(line: string): string {
  return line.replace(/\s\^[A-Za-z0-9-]+$/, '');
}

const plain = (content: Inline[]): string => content.map((c) => (c.kind === 'text' ? c.text : c.label)).join('').trim();

/**
 * Takes out the sections with only "None.", and gives their names. The note
 * keeps these sections: only the page is shorter.
 */
export function splitEmpty(blocks: readonly Block[]): { blocks: Block[]; empty: string[] } {
  const out: Block[] = [];
  const empty: string[] = [];
  for (let i = 0; i < blocks.length; i++) {
    const [head, only, after] = [blocks[i], blocks[i + 1], blocks[i + 2]];
    const alone = !after || after.kind === 'heading';
    if (head.kind === 'heading' && only && only.kind !== 'heading' && alone && plain(only.content) === 'None.') {
      empty.push(plain(head.content));
      i++;
    } else {
      out.push(head);
    }
  }
  return { blocks: out, empty };
}

export function parseMarkdown(text: string): Block[] {
  const blocks: Block[] = [];
  for (const raw of text.split('\n')) {
    const line = stripBlockId(raw.trimEnd());
    // A callout (`> [!warning] …`): the page shows this warning from its own data.
    if (!line.trim() || line.startsWith('<!--') || line.startsWith('>')) continue;
    let m: RegExpMatchArray | null;
    if ((m = line.match(/^(#{2,3})\s+(.*)$/))) {
      blocks.push({ kind: 'heading', level: m[1].length as 2 | 3, content: parseInline(m[2]) });
    } else if ((m = line.match(/^\s*[-*]\s+\[([ xX])\]\s+(.*)$/))) {
      blocks.push({ kind: 'item', checked: m[1] !== ' ', content: parseInline(m[2]) });
    } else if ((m = line.match(/^\s*(?:[-*]|\d+\.)\s+(.*)$/))) {
      blocks.push({ kind: 'item', checked: null, content: parseInline(m[1]) });
    } else if (!line.startsWith('# ')) {
      blocks.push({ kind: 'para', content: parseInline(line) });
    }
  }
  return blocks;
}
