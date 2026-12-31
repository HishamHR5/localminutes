import type { ActionItemInfo, MeetingItem, TranscriptLine } from './generated/types';

/**
 * Plain text for the clipboard (Teams chat, email): Obsidian links become
 * names and times, Markdown marks go away.
 */
export function plainLinks(text: string): string {
  return (
    text
      // ▶ play links in transcript lines.
      .replace(/\s*\[▶\]\([^)]*\)/g, '')
      // A time link: ([[Note#^t-0003|02:00]]) -> (02:00)
      .replace(/\[\[[^\]|]*#\^[^\]|]*\|([^\]]*)\]\]/g, '$1')
      // [[Note|Alias]] -> Alias, [[Name]] -> Name
      .replace(/\[\[[^\]|]*\|([^\]]*)\]\]/g, '$1')
      .replace(/\[\[([^\]#]*)(#[^\]]*)?\]\]/g, '$1')
      // Bold, block ids.
      .replace(/\*\*([^*]+)\*\*/g, '$1')
      .replace(/\s\^[A-Za-z0-9-]+$/gm, '')
  );
}

function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const mm = String(Math.floor((s % 3600) / 60)).padStart(2, '0');
  const ss = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function header(m: MeetingItem): string {
  const when = [m.date, m.start].filter(Boolean).join(' ');
  const len = m.duration_min ? ` (${m.duration_min} min)` : '';
  const who = m.speakers.length ? `\nSpeakers: ${m.speakers.join(', ')}` : '';
  return `${m.title}\n${when}${len}${who}`;
}

/** The summary and the action items as plain text. */
export function summaryText(m: MeetingItem, summary: string, actions: readonly ActionItemInfo[]): string {
  const body = plainLinks(summary)
    .split('\n')
    // `> [!warning] Sound problem` and its text: about the recording, not the meeting.
    .filter((l) => !l.startsWith('>'))
    .map((l) => l.replace(/^#{2,6}\s+/, ''))
    .join('\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
  const parts = [header(m), body];
  if (actions.length) {
    const items = actions.map((a) => {
      const owner = a.owner ? ` — ${plainLinks(a.owner)}` : '';
      const due = a.due ? ` (due ${a.due})` : '';
      return `- [${a.done ? 'x' : ' '}] ${plainLinks(a.task)}${owner}${due}`;
    });
    parts.push(`Action items\n${items.join('\n')}`);
  }
  return parts.join('\n\n') + '\n';
}

/** One line per turn: `[mm:ss] Speaker: text`. */
export function transcriptText(m: MeetingItem, lines: readonly TranscriptLine[]): string {
  const body = lines.map((l) => `[${clock(l.start_ms)}] ${l.speaker}: ${plainLinks(l.text)}`).join('\n');
  return `${header(m)}\n\n${body}\n`;
}

/** Writes text to the clipboard. Falls back to a hidden text field. */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    // The Clipboard API can be missing; use the old way.
  }
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.style.position = 'fixed';
  area.style.opacity = '0';
  document.body.appendChild(area);
  area.select();
  const ok = document.execCommand('copy');
  area.remove();
  if (!ok) throw new Error('The text could not be copied.');
}
