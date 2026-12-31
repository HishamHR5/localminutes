import { Service, inject, signal } from '@angular/core';

import { Backend } from './backend';
import { type Block, parseMarkdown } from './markdown';

/** One question and its answer. */
export interface Turn {
  question: string;
  answer: Block[] | null;
  text: string;
  found: boolean;
  error: string | null;
  saved: string | null;
  /** "10:42": the time of the question. */
  asked: string;
  /** Date.now() when the question was sent. */
  started: number;
  /** Milliseconds until the answer came. */
  took: number;
}

const CLOCK = new Intl.DateTimeFormat('en-GB', { hour: '2-digit', minute: '2-digit' });

/**
 * The questions on the Ask page. The conversation lives here and not in the
 * page, so an answer also arrives while another page is open. It stays until
 * "New question" or until the window closes.
 */
@Service()
export class Conversation {
  private readonly backend = inject(Backend);

  readonly turns = signal<Turn[]>([]);
  /** The text in the question field. */
  readonly draft = signal('');
  readonly pending = signal(false);
  private id: string | null = null;

  constructor() {
    if (!this.backend.available) return;
    void this.backend.on('ask_done', (d) => {
      if (d.conversation_id !== this.id || !this.pending()) return;
      this.updateLast((t) => ({
        ...t,
        text: d.text,
        found: d.found,
        error: d.error,
        answer: d.error ? null : parseMarkdown(d.text),
        took: Date.now() - t.started,
      }));
      this.pending.set(false);
    });
  }

  async send(): Promise<void> {
    const question = this.draft().trim();
    if (!question || this.pending()) return;
    this.draft.set('');
    this.pending.set(true);
    const started = Date.now();
    this.turns.update((ts) => [
      ...ts,
      { question, answer: null, text: '', found: false, error: null, saved: null, asked: CLOCK.format(started), started, took: 0 },
    ]);
    try {
      this.id = await this.backend.ask(question, this.id);
    } catch (e) {
      this.updateLast((t) => ({ ...t, error: String(e) }));
      this.pending.set(false);
    }
  }

  reset(): void {
    this.id = null;
    this.turns.set([]);
  }

  change(turn: Turn, change: Partial<Turn>): void {
    this.turns.update((ts) => ts.map((t) => (t === turn ? { ...t, ...change } : t)));
  }

  private updateLast(f: (t: Turn) => Turn): void {
    this.turns.update((ts) => [...ts.slice(0, -1), f(ts[ts.length - 1])]);
  }
}
