import { parseInline, parseMarkdown, splitEmpty } from './markdown';

describe('markdown', () => {
  it('reads times, people and strong text', () => {
    const t = parseInline('**[[Samantha]]:** Ship it ([[D - transcript#^t-0005|00:20]])');
    expect(t).toEqual([
      { kind: 'link', label: 'Samantha', note: 'Samantha', strong: true },
      { kind: 'text', text: ':', strong: true },
      { kind: 'text', text: ' Ship it ', strong: false },
      { kind: 'time', label: '00:20', note: 'D - transcript', block: 't-0005', strong: false },
    ]);
  });

  it('reads headings, tasks and lists, and drops block ids', () => {
    const b = parseMarkdown('<!-- lm:begin summary -->\n## Overview\nText.\n- [ ] Fix it ^lm-ai-001\n- [x] Done\n- Plain\n### Topic');
    expect(b.map((x) => x.kind)).toEqual(['heading', 'para', 'item', 'item', 'item', 'heading']);
    expect(b[2]).toEqual({ kind: 'item', checked: false, content: [{ kind: 'text', text: 'Fix it', strong: false }] });
    expect(b[3]).toMatchObject({ checked: true });
    expect(b[4]).toMatchObject({ checked: null });
  });

  it('drops the sound warning: the page shows it from its own data', () => {
    const b = parseMarkdown('> [!warning] Sound problem\n> No sound from Teams.\n\n## Overview\nText.');
    expect(b.map((x) => x.kind)).toEqual(['heading', 'para']);
  });

  it('takes out the sections with only "None."', () => {
    const text = '## Overview\nNone.\nBut this counts.\n## Decisions\n- None.\n## Topics\n### Plan\nText.\n## Open questions\n- None.';
    const r = splitEmpty(parseMarkdown(text));
    expect(r.empty).toEqual(['Decisions', 'Open questions']);
    expect(r.blocks.map((x) => x.kind)).toEqual(['heading', 'para', 'para', 'heading', 'heading', 'para']);
    expect(splitEmpty([])).toEqual({ blocks: [], empty: [] });
  });
});
