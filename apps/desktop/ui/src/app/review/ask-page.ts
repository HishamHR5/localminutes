import { Component, DestroyRef, ElementRef, computed, effect, inject, signal, untracked, viewChild } from '@angular/core';

import { Backend } from '../core/backend';
import { Directory } from '../core/directory';
import { Conversation, type Turn } from '../core/conversation';
import type { MeetingItem } from '../core/generated/types';
import { copyText, plainLinks } from '../core/plaintext';
import { InlineText } from './inline-text';

/** Ask a question about past meetings. Answers cite the transcript lines. */
@Component({
  selector: 'lm-ask-page',
  imports: [InlineText],
  host: { '[class.is-start]': '!turns().length' },
  template: `
    <header class="ui-top" data-tauri-drag-region="deep">
      <h1>Ask</h1>
      <p>The answers come from your notes. Nothing leaves this Mac.</p>
      <button class="lm-btn lm-btn--sm" type="button" (click)="reset()" [disabled]="pending() || !turns().length">New question</button>
    </header>

    <div class="columns">
    <div class="main">
    <div class="log" #log>
      <div class="col">
        @if (!turns().length) {
          <section class="start" aria-labelledby="start-title">
            <h2 id="start-title" class="lm-heading">Ask your meetings</h2>
            <p class="lm-small">The summary model reads your meetings on this Mac and answers with links to the lines. If the meetings do not tell, the answer says so.</p>
            <ul class="examples">
              @for (e of examples; track e) {
                <li><button type="button" class="lm-btn lm-btn--sm" (click)="draft.set(e); send()">{{ e }}</button></li>
              }
            </ul>
          </section>
        }

        @for (t of turns(); track $index; let last = $last) {
          <section class="turn" [id]="'turn-' + $index">
            <div class="q">
              <span class="lm-small lm-faint">You asked · <span class="lm-mono">{{ t.asked }}</span></span>
              <p class="q__text">{{ t.question }}</p>
            </div>
            @if (t.error) {
              <p class="lm-alert" role="alert">{{ t.error }}</p>
            } @else if (t.answer) {
              <div class="answer" [class.not-found]="!t.found">
                <div class="answer__head">
                  <h2 class="answer__title">{{ t.found ? 'Answer' : 'No answer in your meetings' }}</h2>
                  <span class="lm-small lm-faint lm-mono">{{ seconds(t.took) }}</span>
                </div>
                <div class="answer__body">
                  @for (b of t.answer; track $index) {
                    @switch (b.kind) {
                      @case ('heading') {<p class="h"><lm-inline [content]="b.content" /></p>}
                      @case ('item') {<p class="li"><lm-inline [content]="b.content" /></p>}
                      @case ('para') {<p><lm-inline [content]="b.content" /></p>}
                    }
                  }
                </div>
                <div class="tools">
                  @if (t.found) {
                    @if (t.saved !== null) {
                      <button type="button" class="lm-btn lm-btn--sm" (click)="openSaved(t.saved)">Open the saved note</button>
                    } @else {
                      <button type="button" class="lm-btn lm-btn--sm lm-btn--main" (click)="save(t)">Save answer</button>
                    }
                  }
                  <button type="button" class="lm-btn lm-btn--sm" [class.lm-btn--copied]="copied() === t" (click)="copy(t)">
                    {{ copied() === t ? 'Copied ✓' : 'Copy answer' }}
                  </button>
                  <span class="sr-only" aria-live="polite">{{ copied() === t ? 'Copied to the clipboard' : '' }}</span>
                  @if (t.found) {
                    <span class="lm-small lm-faint tools__hint">Check the sources. A local model can make mistakes.</span>
                  }
                </div>
              </div>
            } @else if (last && pending()) {
              <div class="wait" aria-live="polite" aria-labelledby="wait-title">
                <div class="answer__head">
                  <h2 id="wait-title" class="answer__title">Looking through your meetings</h2>
                  <span class="lm-small lm-faint lm-mono">{{ seconds(now() - t.started) }}</span>
                </div>
                <div class="wait__bar" aria-hidden="true"><span></span></div>
                <p class="wait__note">This can take up to 1 minute. You can use other pages. The answer stays here when it is ready.</p>
              </div>
            }
          </section>
        }
      </div>
    </div>

    <form class="composer" (submit)="$event.preventDefault(); send()">
      <div class="composer__col">
        <div class="composer__box">
          <textarea #question rows="1" placeholder="Ask about your meetings" aria-label="Question about your meetings" aria-describedby="ask-keys"
            [value]="draft()" (input)="draft.set($any($event.target).value)" (keydown.enter)="onEnter($event)"></textarea>
          <button class="lm-btn lm-btn--main" type="submit" [disabled]="pending() || !draft().trim()">Ask</button>
        </div>
        <span id="ask-keys" class="composer__keys">Return asks. Shift + Return adds a line.</span>
      </div>
    </form>
    </div>

    <section class="aside" aria-label="Help for questions">
      @if (turns().length > 1) {
        <section>
          <h2 class="lm-heading">Your questions</h2>
          <ol class="list">
            @for (t of turns(); track $index) {
              <li><button type="button" class="lm-row" (click)="show($index)"><span class="lm-row__title">{{ t.question }}</span></button></li>
            }
          </ol>
        </section>
      }
      @if (recent().length) {
        <section>
          <h2 class="lm-heading">Ask about one meeting</h2>
          <p class="lm-small">A click puts a question in the field. You can change it before you ask.</p>
          <ul class="list">
            @for (m of recent(); track m.lm_id) {
              <li>
                <button type="button" class="lm-row" (click)="askAbout(m)">
                  <span class="lm-row__title">{{ m.title }}</span>
                  <span class="lm-row__meta">{{ m.date }}{{ m.start ? ', ' + m.start : '' }}</span>
                </button>
              </li>
            }
          </ul>
        </section>
      }
    </section>
    </div>
  `,
  styles: `
    :host { display: flex; flex-direction: column; height: 100vh; background: var(--lm-bg); }
    .columns { flex: 1; min-height: 0; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 1fr); }
    .main { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
    .aside { display: none; min-width: 0; overflow-y: auto; padding: 18px 20px 24px; border-left: 1px solid var(--lm-border); background: var(--lm-bg-subtle); }
    .aside > section + section { margin-top: 22px; }
    .list { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 320px), 1fr)); gap: 2px 8px; margin: 8px -10px 0; padding: 0; list-style: none; }
    .list li { min-width: 0; }
    @container page (min-width: 1000px) {
      .columns { grid-template-columns: minmax(0, 900px) minmax(280px, 1fr); }
      .aside { display: block; }
    }
    .log { flex: 1; min-height: 0; overflow-y: auto; }
    .col { display: flex; flex-direction: column; gap: 18px; max-width: 900px; padding: 18px 28px 24px; }
    /* No question yet: the field is directly below the examples. */
    :host(.is-start) .log { flex: none; }
    :host(.is-start) .composer { padding-top: 0; border-top: 0; }
    .start { display: flex; flex-direction: column; gap: 8px; }
    .start .lm-small { color: var(--lm-text-2); max-width: 78ch; }
    .examples { display: flex; flex-wrap: wrap; gap: 8px; margin: 6px 0 0; padding: 0; list-style: none; }
    .turn { display: flex; flex-direction: column; gap: 18px; }
    .turn + .turn { padding-top: 22px; border-top: 1px solid var(--lm-border); }
    .q { display: flex; flex-direction: column; gap: 4px; }
    .q__text { font-size: 17px; line-height: 25px; font-weight: 600; overflow-wrap: anywhere; }
    .answer, .wait { display: flex; flex-direction: column; gap: 14px; padding-top: 18px; border-top: 1px solid var(--lm-border); }
    .answer__head { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
    .answer__title { font: var(--lm-text-heading); }
    .answer__body { display: flex; flex-direction: column; gap: 10px; font: var(--lm-text-reading); line-height: 26px; }
    .not-found .answer__body { color: var(--lm-text-2); }
    .h { font-weight: 600; }
    .li { position: relative; padding-left: 18px; }
    .li::before { content: ''; position: absolute; left: 4px; top: 11px; width: 5px; height: 5px; border-radius: 50%; background: var(--lm-text-3); }
    .tools { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .tools__hint { margin-left: 6px; }
    .wait__bar { position: relative; height: 3px; border-radius: 2px; background: var(--lm-border); overflow: hidden; }
    .wait__bar span {
      position: absolute; left: 0; width: 38%; height: 100%; border-radius: 2px; background: var(--lm-accent);
      animation: lm-slide 1.6s ease-in-out infinite;
    }
    @keyframes lm-slide { from { transform: translateX(-100%); } to { transform: translateX(270%); } }
    @media (prefers-reduced-motion: reduce) { .wait__bar span { animation: none; width: 100%; opacity: 0.5; } }
    .wait__note { padding: 12px 14px; border-radius: var(--lm-radius-md); background: var(--lm-raised); font: var(--lm-text-body); line-height: 19px; color: var(--lm-text-2); }
    .composer { flex: none; padding: 14px 28px 18px; border-top: 1px solid var(--lm-border); background: var(--lm-bg); }
    .composer__col { display: flex; flex-direction: column; gap: 6px; max-width: 844px; }
    .composer__box {
      display: flex; align-items: flex-end; gap: 10px; padding: 8px 8px 8px 12px;
      border: 1px solid var(--lm-control); border-radius: var(--lm-radius-md); background: var(--lm-bg);
    }
    .composer__box:focus-within { border-color: var(--lm-accent); box-shadow: 0 0 0 3px var(--lm-accent-soft); }
    .composer textarea {
      flex: 1; min-width: 0; min-height: 30px; max-height: 120px; padding: 5px 0; border: 0; outline: none; resize: none;
      background: transparent; color: var(--lm-text); font-size: 14px; line-height: 20px; field-sizing: content;
    }
    .composer textarea::placeholder { color: var(--lm-text-3); }
    .composer__keys { font: var(--lm-text-label); color: var(--lm-text-3); }
  `,
})
export class AskPage {
  private readonly backend = inject(Backend);
  private readonly dir = inject(Directory);
  private readonly talk = inject(Conversation);
  private readonly logEl = viewChild<ElementRef<HTMLElement>>('log');
  private readonly questionEl = viewChild<ElementRef<HTMLTextAreaElement>>('question');

  protected readonly examples = ['What are my open tasks?', 'What did we decide last week?', 'Who talked about the budget?'];
  protected readonly turns = this.talk.turns;
  protected readonly draft = this.talk.draft;
  protected readonly pending = this.talk.pending;
  protected readonly recent = computed(() => this.dir.meetings().slice(0, 16));
  /** The time now, updated every second while a question waits. */
  protected readonly now = signal(Date.now());
  /** The turn whose answer was copied last, for 2 s. */
  protected readonly copied = signal<Turn | null>(null);
  private copiedTimer: ReturnType<typeof setTimeout> | undefined;

  constructor() {
    const tick = setInterval(() => {
      if (this.pending()) this.now.set(Date.now());
    }, 1000);
    inject(DestroyRef).onDestroy(() => clearInterval(tick));
    if (!this.backend.available) return;
    void this.dir.refresh();
    // A new question, or a new answer: go to the end.
    effect(() => {
      if (!this.turns().length) return;
      untracked(() => queueMicrotask(() => this.logEl()?.nativeElement.scrollTo({ top: 1e9, behavior: 'smooth' })));
    });
  }

  /** Puts a question about one meeting in the field. */
  protected askAbout(m: MeetingItem): void {
    this.draft.set(`What are the main points of "${m.title}" on ${m.date}?`);
    this.questionEl()?.nativeElement.focus();
  }

  protected show(index: number): void {
    document.getElementById(`turn-${index}`)?.scrollIntoView({ block: 'start' });
  }

  protected onEnter(e: Event): void {
    const k = e as KeyboardEvent;
    if (!k.shiftKey) {
      k.preventDefault();
      void this.send();
    }
  }

  protected async send(): Promise<void> {
    this.now.set(Date.now());
    await this.talk.send();
  }

  protected reset(): void {
    this.talk.reset();
  }

  protected async save(t: Turn): Promise<void> {
    try {
      const uri = await this.backend.saveAnswer(t.question, t.text);
      this.talk.change(t, { saved: uri ?? '' });
    } catch (e) {
      this.talk.change(t, { error: String(e) });
    }
  }

  /** "0:24" */
  protected seconds(ms: number): string {
    const s = Math.max(0, Math.round(ms / 1000));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  }

  protected async copy(t: Turn): Promise<void> {
    try {
      await copyText(`${t.question}\n\n${plainLinks(t.text)}`);
      this.copied.set(t);
      clearTimeout(this.copiedTimer);
      this.copiedTimer = setTimeout(() => this.copied.set(null), 2000);
    } catch (e) {
      this.talk.change(t, { error: String(e) });
    }
  }

  protected openSaved(uri: string): void {
    if (uri) void this.backend.openObsidianLink(uri);
  }
}
