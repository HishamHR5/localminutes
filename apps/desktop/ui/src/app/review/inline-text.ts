import { Component, inject, input } from '@angular/core';

import { Directory } from '../core/directory';
import type { Inline } from '../core/markdown';

/** Renders parsed Markdown text. Times jump to the transcript line. */
@Component({
  selector: 'lm-inline',
  template: `@for (t of content(); track $index) {
    @switch (t.kind) {
      @case ('text') {
        @if (t.strong) {<strong>{{ t.text }}</strong>} @else {{{ t.text }}}
      }
      @case ('time') {
        <button type="button" class="time" (click)="dir.open(t)" [title]="'Play from ' + t.label">{{ t.label }}</button>
      }
      @case ('link') {
        <button type="button" class="link" [class.strong]="t.strong" (click)="dir.open(t)">{{ t.label }}</button>
      }
    }
  }`,
  styles: `
    :host { display: inline; }
    button { font: inherit; color: inherit; background: none; border: 0; padding: 0; cursor: pointer; }
    .link { color: var(--lm-accent-text); text-decoration: none; }
    .link:hover { text-decoration: underline; text-underline-offset: 3px; }
    .strong { font-weight: 600; }
    .time {
      padding: 1px 6px;
      border-radius: var(--lm-radius-xs);
      background: var(--lm-accent-soft);
      color: var(--lm-accent-text);
      font-family: var(--lm-font-mono);
      font-size: 0.85em;
      font-weight: 600;
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    .time:hover { background: var(--lm-accent); color: var(--lm-on-accent); }
  `,
})
export class InlineText {
  readonly content = input.required<Inline[]>();
  protected readonly dir = inject(Directory);
}
