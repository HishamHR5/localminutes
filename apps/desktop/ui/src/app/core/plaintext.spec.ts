import { describe, expect, it } from 'vitest';
import type { MeetingItem } from './generated/types';
import { plainLinks, summaryText, transcriptText } from './plaintext';

const meeting: MeetingItem = {
  lm_id: 'm-1', title: 'Release plan', date: '2026-12-16', start: '09:15', duration_min: 32, status: 'processed',
  speakers: ['Hisham', 'Asha'], obsidian_uri: null, note_name: 'A', transcript_name: 'A - transcript',
};

describe('plain text for the clipboard', () => {
  it('turns Obsidian links into names and times', () => {
    expect(plainLinks('- Ship on Monday — [[Asha]] ([[A - transcript#^t-0003|02:00]])')).toBe('- Ship on Monday — Asha (02:00)');
    expect(plainLinks('- **[[Hisham|Me]]:** A point.')).toBe('- Me: A point.');
    expect(plainLinks('Hello [▶](localminutes://open?meeting=m-1&t=5) ^t-0001')).toBe('Hello');
  });

  it('writes the summary with headings and action items', () => {
    const text = summaryText(meeting, '## Overview\nWe planned.\n\n## Decisions\n- Ship — [[Asha]] ([[A - transcript#^t-0003|02:00]])', [
      { lm_id: 'm-1', ai_id: 'a1', task: 'Tell support', owner: 'Hisham', due: '2026-12-18', done: false, date: '2026-12-16', meeting_title: 'Release plan', obsidian_uri: null },
    ]);
    expect(text).toBe(
      'Release plan\n2026-12-16 09:15 (32 min)\nSpeakers: Hisham, Asha\n\nOverview\nWe planned.\n\nDecisions\n- Ship — Asha (02:00)\n\n' +
        'Action items\n- [ ] Tell support — Hisham (due 2026-12-18)\n',
    );
  });

  it('does not copy the sound warning', () => {
    const text = summaryText(meeting, '> [!warning] Sound problem\n> No sound from Teams.\n\n## Overview\nWe planned.', []);
    expect(text).not.toContain('Sound problem');
    expect(text).not.toContain('No sound');
    expect(text).toContain('Asha\n\nOverview\nWe planned.');
  });

  it('writes one transcript line per turn', () => {
    const text = transcriptText(meeting, [{ block_id: 't-0001', start_ms: 65000, end_ms: 70000, speaker: 'Asha', text: 'Hi.' }]);
    expect(text.endsWith('\n\n[01:05] Asha: Hi.\n')).toBe(true);
  });
});
