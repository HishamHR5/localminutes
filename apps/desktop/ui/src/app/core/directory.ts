import { Service, computed, inject, signal } from '@angular/core';
import { Router } from '@angular/router';

import { Backend } from './backend';
import type { MeetingItem, NotesApp } from './generated/types';
import type { Inline } from './markdown';

/**
 * The meeting list, shared by the pages of the review window. It also turns
 * note links (`[[note#^t-0005|00:20]]`) into places in the app.
 */
@Service()
export class Directory {
  private readonly backend = inject(Backend);
  private readonly router = inject(Router);

  readonly meetings = signal<MeetingItem[]>([]);
  readonly error = signal<string | null>(null);

  /** The app for the notes (setting): the labels of the open buttons follow it. */
  readonly notesApp = signal<NotesApp>('obsidian');
  readonly openLabel = computed(() => (this.notesApp() === 'obsidian' ? 'Open in Obsidian' : 'Open note'));
  /** Where you tick action items. */
  readonly noteApp = computed(() => (this.notesApp() === 'obsidian' ? 'Obsidian' : 'the meeting note'));

  async refresh(): Promise<void> {
    if (!this.backend.available) return;
    try {
      const [meetings, settings] = await Promise.all([this.backend.listMeetings(), this.backend.getSettings()]);
      this.notesApp.set(settings.notes_app);
      this.meetings.set(meetings);
      this.error.set(null);
    } catch (e) {
      this.error.set(String(e));
    }
  }

  meetingForNote(note: string): MeetingItem | undefined {
    const n = note.toLowerCase();
    return this.meetings().find((m) => m.note_name.toLowerCase() === n || m.transcript_name?.toLowerCase() === n);
  }

  /** Opens what a link in a summary or an answer points to. */
  open(token: Inline): void {
    if (token.kind === 'text') return;
    const m = this.meetingForNote(token.note);
    if (m) {
      const queryParams = token.kind === 'time' ? { block: token.block } : {};
      void this.router.navigate(['/meetings', m.lm_id], { queryParams });
    } else {
      void this.router.navigate(['/people'], { queryParams: { name: token.note } });
    }
  }
}
