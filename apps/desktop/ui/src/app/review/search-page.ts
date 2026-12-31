import { Component, Service, computed, inject, signal } from '@angular/core';
import { Router } from '@angular/router';

import { Backend, type SearchMode } from '../core/backend';
import { Directory } from '../core/directory';
import type { SearchResult } from '../core/generated/types';
import { type Part, highlight } from '../core/highlight';
import { clock } from './speakers';

/** The last searches, until the window closes. They are not saved. */
@Service()
export class LastSearches {
  readonly texts = signal<string[]>([]);

  add(text: string): void {
    this.texts.update((all) => [text, ...all.filter((t) => t.toLowerCase() !== text.toLowerCase())].slice(0, 8));
  }
}

interface Hit {
  result: SearchResult;
  parts: Part[];
}

interface Group {
  id: string;
  title: string;
  date: string;
  hits: Hit[];
}

/** Search all meetings: by words (on this Mac) or by meaning (search model). */
@Component({
  selector: 'lm-search-page',
  template: `
    <header class="ui-top" data-tauri-drag-region="deep">
      <h1>Search</h1>
      <p>Find a sentence in any meeting. "Meaning" also finds similar words.</p>
    </header>
    <div class="ui-page">
      <form class="bar" (submit)="$event.preventDefault(); run()">
        <input class="ui-input q" type="search" placeholder="For example: login bug" aria-label="Search text" [value]="query()" (input)="type($any($event.target).value)" />
        <div class="ui-segmented" role="group" aria-label="Search type">
          <button type="button" [attr.aria-pressed]="mode() === 'text'" (click)="setMode('text')">Words</button>
          <button type="button" [attr.aria-pressed]="mode() === 'semantic'" (click)="setMode('semantic')">Meaning</button>
        </div>
        <button class="ui-btn ui-btn--main" type="submit" [disabled]="busy() || !query().trim()">Search</button>
      </form>

      @if (problem(); as p) {
        <p class="ui-problem" role="alert">{{ p }}</p>
      }
      <p class="ui-muted count" role="status">{{ count() }}</p>
      @if (groups(); as gs) {
        <div class="ui-columns">
          @for (g of gs; track g.id) {
            <section class="group" [attr.aria-labelledby]="'g-' + g.id">
              <h2 class="group__head" [id]="'g-' + g.id">
                <span class="group__title">{{ g.title }}</span>
                <span class="group__meta">{{ g.date }} · {{ g.hits.length }} {{ g.hits.length === 1 ? 'result' : 'results' }}</span>
              </h2>
              <ol class="results">
                @for (h of g.hits; track $index) {
                  <li>
                    <button type="button" class="hit" (click)="open(h.result)">
                      <span class="hit__time">{{ h.result.start_ms === null ? 'Note' : clock(h.result.start_ms) }}</span>
                      <span class="hit__text">@if (h.result.speaker) {<strong>{{ h.result.speaker }}:&nbsp;</strong>}@for (p of h.parts; track $index) {@if (p.hit) {<mark>{{ p.text }}</mark>} @else {{{ p.text }}}}</span>
                    </button>
                  </li>
                }
              </ol>
            </section>
          }
        </div>
      } @else {
        @if (last.texts().length) {
          <section class="start" aria-labelledby="last-title">
            <h2 class="group__title" id="last-title">Your last searches</h2>
            <ul class="chips">
              @for (t of last.texts(); track t) {
                <li><button type="button" class="lm-chip" (click)="query.set(t); run()">{{ t }}</button></li>
              }
            </ul>
          </section>
        }
        @if (recent().length) {
          <section class="start" aria-labelledby="recent-title">
            <h2 class="group__title" id="recent-title">Recent meetings</h2>
            <ul class="recent">
              @for (m of recent(); track m.lm_id) {
                <li>
                  <button type="button" class="lm-row recent__row" (click)="openMeeting(m.lm_id)">
                    <span class="lm-row__title">{{ m.title }}</span>
                    <span class="lm-row__meta">{{ m.date }}{{ m.start ? ', ' + m.start : '' }}{{ m.duration_min === null ? '' : ' · ' + m.duration_min + ' min' }}</span>
                  </button>
                </li>
              }
            </ul>
          </section>
        }
      }
    </div>
  `,
  styles: `
    .bar { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; margin-bottom: 12px; }
    .q { flex: 1 1 280px; }
    .count { font: var(--lm-text-small); }
    .count:not(:empty) { margin-bottom: 10px; }
    .group { min-width: 0; border: 1px solid var(--lm-border); border-radius: var(--lm-radius-md); padding: 10px 6px 6px; }
    .group__head { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; margin: 0 0 4px; padding: 0 8px; }
    .group__title { min-width: 0; overflow-wrap: anywhere; font: var(--lm-text-heading); }
    .group__meta { flex: none; font: var(--lm-text-small); color: var(--lm-text-2); font-variant-numeric: tabular-nums; }
    .results { list-style: none; margin: 0; padding: 0; }
    .hit { display: grid; grid-template-columns: 52px minmax(0, 1fr); gap: 8px; width: 100%; padding: 5px 8px; border: 0; border-radius: var(--lm-radius-sm);
      background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; }
    .hit:hover { background: var(--lm-raised); }
    .hit:focus-visible { outline-offset: calc(var(--lm-focus-width) * -1); }
    .hit__time { font: var(--lm-text-time); line-height: 20px; font-variant-numeric: tabular-nums; color: var(--lm-accent-text); }
    .hit__text { max-width: 100ch; font-size: 14px; line-height: 20px; overflow-wrap: anywhere; }
    .start { margin-top: 20px; }
    .chips { display: flex; flex-wrap: wrap; gap: 6px; margin: 8px 0 0; padding: 0; list-style: none; }
    .recent { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr)); gap: 8px; margin: 8px 0 0; padding: 0; list-style: none; }
    .recent li { min-width: 0; }
    .recent__row { border: 1px solid var(--lm-border); }
  `,
})
export class SearchPage {
  private readonly backend = inject(Backend);
  private readonly router = inject(Router);
  private readonly dir = inject(Directory);
  protected readonly last = inject(LastSearches);

  protected readonly query = signal('');
  protected readonly mode = signal<SearchMode>('text');
  protected readonly results = signal<SearchResult[] | null>(null);
  /** The text of the search that made the results. */
  private readonly searched = signal('');
  protected readonly busy = signal(false);
  protected readonly problem = signal<string | null>(null);
  protected readonly clock = clock;

  protected readonly recent = computed(() => this.dir.meetings().slice(0, 12));

  protected readonly count = computed(() => {
    const rs = this.results();
    if (!rs) return '';
    if (!rs.length) return 'Nothing found. Try other words, or use "Meaning".';
    const meetings = this.groups()?.length ?? 0;
    return `${rs.length} ${rs.length === 1 ? 'result' : 'results'} in ${meetings} ${meetings === 1 ? 'meeting' : 'meetings'}`;
  });

  /** The results of each meeting together. The meeting with the best result is first. */
  protected readonly groups = computed<Group[] | null>(() => {
    const rs = this.results();
    if (!rs) return null;
    const groups = new Map<string, Group>();
    for (const r of rs) {
      let g = groups.get(r.lm_id);
      if (!g) groups.set(r.lm_id, (g = { id: r.lm_id, title: r.title, date: r.date, hits: [] }));
      g.hits.push({ result: r, parts: highlight(r.text, this.searched()) });
    }
    return [...groups.values()];
  });

  /** An empty field shows the start of the page again. */
  protected type(text: string): void {
    this.query.set(text);
    if (!text.trim()) {
      this.results.set(null);
      this.problem.set(null);
    }
  }

  protected setMode(m: SearchMode): void {
    this.mode.set(m);
    if (this.query().trim()) void this.run();
  }

  protected async run(): Promise<void> {
    const q = this.query().trim();
    if (!q) return;
    this.busy.set(true);
    this.problem.set(null);
    this.last.add(q);
    try {
      const results = await this.backend.search(q, this.mode());
      // The user can change the text while the search runs.
      if (this.query().trim() !== q) return;
      this.searched.set(q);
      this.results.set(results);
    } catch (e) {
      this.results.set(null);
      this.problem.set(String(e));
    } finally {
      this.busy.set(false);
    }
  }

  protected open(r: SearchResult): void {
    const queryParams = r.start_ms !== null ? { t: r.start_ms } : {};
    void this.router.navigate(['/meetings', r.lm_id], { queryParams });
  }

  protected openMeeting(id: string): void {
    void this.router.navigate(['/meetings', id]);
  }
}
