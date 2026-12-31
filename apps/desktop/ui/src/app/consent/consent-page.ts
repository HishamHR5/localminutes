import { Component, DestroyRef, inject, signal } from '@angular/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

import { Backend } from '../core/backend';
import type { ConsentRequest } from '../core/generated/types';

/**
 * The Record / Skip prompt (hard constraint 5). The app records nothing
 * until the user clicks Record. The window opens without the keyboard focus,
 * and no button has the focus at the start: a key that the user presses in
 * another app must not start a recording. Escape means Skip.
 */
@Component({
  selector: 'lm-consent-page',
  host: { '(document:keydown.escape)': 'onEscape()', 'data-tauri-drag-region': 'deep' },
  template: `
    <main class="card" aria-labelledby="consent-title">
      @if (request(); as r) {
        <span class="icon" aria-hidden="true">
          @if (r.icon) {
            <img class="icon__app" [src]="'data:image/png;base64,' + r.icon" alt="" draggable="false" />
          } @else {
            <span class="icon__none">
              <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"
                stroke-linejoin="round"><rect x="9" y="3" width="6" height="11" rx="3" /><path d="M5.5 11a6.5 6.5 0 0 0 13 0 M12 17.5V21" /></svg>
            </span>
          }
          <svg class="icon__badge" width="22" height="22" viewBox="0 0 28 28">
            <rect width="28" height="28" rx="7" class="badge__tile" />
            <path d="M8 11v6M11 8v12M14 6v16M17 9v10M20 12v4" class="badge__wave" stroke-width="2" stroke-linecap="round" />
          </svg>
        </span>
        <div class="text">
          <h1 id="consent-title">{{ r.app }} {{ r.browser ? 'uses the microphone' : 'call started' }}</h1>
          <p>{{ r.browser ? 'Is this a meeting? Then record it.' : 'Record this call?' }}</p>
        </div>
        <div class="buttons">
          <button type="button" class="lm-btn" [disabled]="busy()" (click)="answer(false)">Skip</button>
          <button type="button" class="lm-btn lm-btn--main" [disabled]="busy()" (click)="answer(true)">
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
            Record
          </button>
        </div>
      } @else if (loaded()) {
        <div class="text text--only">
          <h1 id="consent-title">No meeting waits for an answer</h1>
          <p>The call ended, or you answered before.</p>
        </div>
        <div class="buttons">
          <button type="button" class="lm-btn" (click)="close()">Close</button>
        </div>
      }
      @if (error(); as e) {
        <p class="error" role="alert">{{ e }}</p>
      }
    </main>
  `,
  styles: `
    :host { display: block; height: 100vh; overflow: auto; background: var(--lm-bg); color: var(--lm-text); -webkit-user-select: none; user-select: none; cursor: default; }
    .card { display: grid; grid-template-columns: 48px minmax(0, 1fr); column-gap: 14px; row-gap: 16px; padding: 18px; }
    .icon { position: relative; width: 48px; height: 48px; }
    /* App icons have an empty edge: make them larger, so that the shape fills the box. */
    .icon__app { display: block; width: 56px; height: 56px; margin: -4px; }
    .icon__none {
      display: flex; align-items: center; justify-content: center; width: 48px; height: 48px;
      border-radius: var(--lm-radius-lg); background: var(--lm-raised); color: var(--lm-text-2);
    }
    /* The ring in the color of the card cuts the badge out of the icon. */
    .icon__badge { position: absolute; right: -5px; bottom: -5px; border-radius: 7px; box-shadow: 0 0 0 2px var(--lm-bg); }
    .badge__tile { fill: var(--lm-accent); }
    .badge__wave { fill: none; stroke: var(--lm-on-accent); }
    .text { display: flex; flex-direction: column; justify-content: center; gap: 3px; min-width: 0; }
    .text--only { grid-column: 1 / -1; min-height: 48px; }
    h1 { font: var(--lm-text-heading); overflow-wrap: anywhere; }
    .text p { font: var(--lm-text-body); color: var(--lm-text-2); }
    .buttons { grid-column: 1 / -1; display: grid; grid-auto-columns: 1fr; grid-auto-flow: column; gap: 8px; }
    .buttons .lm-btn { height: 34px; }
    .error { grid-column: 1 / -1; font: var(--lm-text-small); color: var(--lm-rec-text); }
  `,
})
export class ConsentPage {
  private readonly backend = inject(Backend);
  protected readonly request = signal<ConsentRequest | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal<string | null>(null);
  /** The answer of the app is here: without it, the window stays empty for a moment. */
  protected readonly loaded = signal(false);

  constructor() {
    if (!this.backend.available) {
      return;
    }
    void this.backend
      .getConsent()
      .then((r) => this.request.set(r))
      .finally(() => this.loaded.set(true));
    const unlisten = this.backend.on('consent_requested', (r) => this.request.set(r));
    inject(DestroyRef).onDestroy(() => void unlisten.then((f) => f()));
  }

  protected async answer(record: boolean): Promise<void> {
    this.busy.set(true);
    this.error.set(null);
    try {
      // The backend closes this window.
      await this.backend.answerConsent(record);
    } catch (e) {
      this.error.set(String(e));
      this.busy.set(false);
    }
  }

  protected onEscape(): void {
    if (this.request() && !this.busy()) {
      void this.answer(false);
    } else {
      this.close();
    }
  }

  protected close(): void {
    void getCurrentWindow().close();
  }
}
