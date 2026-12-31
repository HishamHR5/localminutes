import { NgTemplateOutlet } from '@angular/common';
import { Component, DestroyRef, ElementRef, Injector, afterNextRender, computed, inject, signal } from '@angular/core';

import { Backend } from '../core/backend';
import { modelTitle } from '../core/model-names';
import type { AsrModel, DownloadProgress, SpeechModelInfo, SpeechModels, SummaryModelInfo, SummaryModels } from '../core/generated/types';

type Kind = 'speech' | 'summary';

/** "488 MB", "5.2 GB". */
export function size(bytes: number | null | undefined): string {
  if (!bytes) return '';
  return bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.round(bytes / 1e6)} MB`;
}

function order<T extends { selected: boolean; installed: boolean }>(models: readonly T[]): T[] {
  const rank = (m: T) => (m.selected ? 0 : m.installed ? 1 : 2);
  return [...models].sort((a, b) => rank(a) - rank(b));
}

/**
 * The Models page: download, use and delete the speech models and the
 * summary models. Nothing downloads without a click on Download (hard
 * constraint 2). The app works without models: it records, and processes
 * the recordings after a download.
 */
@Component({
  selector: 'lm-models-page',
  template: `
    <header class="ui-top" data-tauri-drag-region="deep">
      <h1>Models</h1>
      <p>All models run on this Mac. A model downloads only when you click Download.</p>
    </header>
    <div class="ui-page">

      <dl class="now" aria-label="Models in use">
        @for (n of inUse(); track n.use) {
          <div class="now__cell" [class.now__cell--none]="!n.ready">
            <dt>{{ n.use }}</dt>
            <dd>{{ n.name }}@if (!n.ready) { (not installed)}</dd>
          </div>
        }
      </dl>

      <div class="blocks">
      <!-- Speech to text -->
      <section class="block block--speech" aria-labelledby="speech-title">
        <h2 id="speech-title" class="block__title">Speech to text</h2>
        <p class="block__intro">Turns the audio of a meeting into text. Select one model for new meetings.</p>
        @if (speech() && !speechReady()) {
          <p class="warn" role="alert">
            @if (!speech()!.shared_installed && anySpeech()) {
              Voice and speaker detection is not installed. Click Download in its row below.
            } @else if (anySpeech()) {
              The selected model is not installed. Click "Use this model" on an installed model.
            } @else {
              No speech model is installed. The app records your meetings, but makes no transcripts. Download a speech model below.
            }
          </p>
        }
        @if (errorFor('speech'); as e) {<p class="ui-problem" role="alert">{{ e }}</p>}

        <ul class="rows">
          @for (m of speechRows(); track m.id) {
            <li class="row" [class.row--on]="m.selected && m.installed">
              <div class="row__text">
                <h3 class="row__name">
                  {{ m.name }}
                  @if (m.recommended) {<span class="tag">Recommended</span>}
                  @if (m.selected && m.installed) {<span class="tag tag--on">In use</span>}
                </h3>
                <p class="row__meta">{{ size(m.size_bytes) }}{{ m.installed ? ' · Installed' : '' }} · {{ m.languages }}</p>
                <p class="row__note">{{ m.note }}</p>
                @if (progressFor('speech', m.id); as p) {
                  <ng-container [ngTemplateOutlet]="bar" [ngTemplateOutletContext]="{ $implicit: p, name: m.name }" />
                }
              </div>
              <div class="row__actions">
                @if (progressFor('speech', m.id)) {
                  <button type="button" class="ui-btn" (click)="cancel()">Stop download</button>
                } @else if (confirming() === 'speech:' + m.id) {
                  <span class="confirm" role="group" (keydown.escape)="closeDelete()" [attr.aria-label]="'Delete ' + m.name">
                    <span>Delete {{ size(m.size_bytes) }}?</span>
                    <button type="button" class="ui-btn ui-btn--danger" (click)="deleteSpeech(m)" [disabled]="busy()">Delete</button>
                    <button type="button" class="ui-btn ui-btn--quiet" data-cancel (click)="closeDelete()">Cancel</button>
                  </span>
                } @else if (m.installed) {
                  @if (!m.selected) {
                    <button type="button" class="ui-btn ui-btn--main" (click)="useSpeech(m)" [disabled]="busy()">Use this model</button>
                  }
                  <button type="button" class="ui-btn ui-btn--quiet" [attr.data-delete]="'speech:' + m.id" (click)="askDelete('speech:' + m.id)"
                    [disabled]="busy()" [attr.aria-label]="'Delete ' + m.name">Delete</button>
                } @else {
                  <button type="button" class="ui-btn" (click)="downloadSpeech(m)" [disabled]="busy() || downloading()"
                    [attr.aria-label]="'Download ' + m.name + ', ' + size(m.size_bytes)">Download</button>
                }
              </div>
            </li>
          }
        </ul>

        @if (speech(); as s) {
          <div class="shared">
            <p>
              <strong>Voice and speaker detection</strong> · {{ size(s.shared_size_bytes) }} ·
              {{ s.shared_installed ? 'Installed' : 'Not installed' }}.
              All speech models need it. It downloads with the first speech model.
            </p>
            @if (s.shared_installed) {
              @if (confirming() === 'shared') {
                <span class="confirm" role="group" (keydown.escape)="closeDelete()" aria-label="Delete voice and speaker detection">
                  <span>Delete {{ size(s.shared_size_bytes) }}?</span>
                  <button type="button" class="ui-btn ui-btn--danger" (click)="deleteShared()" [disabled]="busy()">Delete</button>
                  <button type="button" class="ui-btn ui-btn--quiet" data-cancel (click)="closeDelete()">Cancel</button>
                </span>
              } @else {
                <button type="button" class="ui-btn ui-btn--quiet" [attr.data-delete]="'shared'" (click)="askDelete('shared')" [disabled]="busy() || downloading()"
                  aria-label="Delete voice and speaker detection">Delete</button>
              }
            } @else if (sharedOwner(); as owner) {
              <!-- A speech model is installed: its download gets only the missing parts. -->
              <button type="button" class="ui-btn" (click)="downloadSpeech(owner)" [disabled]="busy() || downloading()"
                [attr.aria-label]="'Download voice and speaker detection, ' + size(s.shared_size_bytes)">Download</button>
            }
          </div>
          <p class="folder">Folder: <span class="lm-mono">{{ s.models_dir }}</span>. Downloads come from GitHub and Hugging Face.</p>
        }
      </section>

      <!-- Summaries -->
      <section class="block block--summary" aria-labelledby="summary-title">
        <h2 id="summary-title" class="block__title">Summaries</h2>
        <p class="block__intro">
          Writes the summary, the decisions and the action items, and answers questions in Ask. Select one model.
        </p>
        @if (summary() && !summaryReady()) {
          <p class="warn" role="alert">No summary model is ready. The app writes notes with "Summary pending" until you download one.</p>
        }
        @if (errorFor('summary'); as e) {<p class="ui-problem" role="alert">{{ e }}</p>}

        <ul class="rows">
          @for (m of summaryRows(); track m.name) {
            <ng-container [ngTemplateOutlet]="llmRow" [ngTemplateOutletContext]="{ $implicit: m, canUse: true }" />
          }
        </ul>

        <div class="own">
          <p>
            <strong>Your own model.</strong> Put a model file (.gguf) in the folder, then open this page again.
            Ask needs a model that can use tools.
          </p>
          <button type="button" class="ui-btn" (click)="openOwnFolder()">Open folder</button>
        </div>
      </section>

      <!-- Search -->
      <section class="block" aria-labelledby="search-title">
        <h2 id="search-title" class="block__title">Search by meaning</h2>
        <p class="block__intro">Finds text with the same meaning in all meetings. Search by words works without this model.</p>
        @if (summary(); as s) {
          <ul class="rows">
            <ng-container [ngTemplateOutlet]="llmRow" [ngTemplateOutletContext]="{ $implicit: s.search, canUse: false }" />
          </ul>
        }
      </section>
      </div>
    </div>

    <ng-template #llmRow let-m let-canUse="canUse">
      <li class="row" [class.row--on]="canUse && m.selected && m.installed">
        <div class="row__text">
          <h3 class="row__name">
            <span>{{ modelTitle(m.name) }}</span>
            @if (m.recommended) {<span class="tag">Recommended</span>}
            @if (canUse && m.selected && m.installed) {<span class="tag tag--on">In use</span>}
            @if (canUse && m.selected && !m.installed) {<span class="tag tag--warn">Selected, not installed</span>}
          </h3>
          <p class="row__meta">
            {{ size(m.size_bytes) || 'Size not known' }}{{ m.installed ? ' · Installed' : '' }}{{ m.in_catalog ? '' : ' · Added by you' }}
          </p>
          @if (m.note) {<p class="row__note">{{ m.note }}</p>}
          @if (m.in_ollama) {<p class="row__note">Ollama on this Mac has this model. The app copies it, with no download.</p>}
          @if (!m.in_catalog && !m.installed) {<p class="row__note">The app cannot download this model. Select a different one.</p>}
          @if (progressFor('summary', m.name); as p) {
            <ng-container [ngTemplateOutlet]="bar" [ngTemplateOutletContext]="{ $implicit: p, name: modelTitle(m.name) }" />
          }
        </div>
        <div class="row__actions">
          @if (progressFor('summary', m.name)) {
            <button type="button" class="ui-btn" (click)="cancel()">Stop download</button>
          } @else if (confirming() === 'summary:' + m.name) {
            <span class="confirm" role="group" (keydown.escape)="closeDelete()" [attr.aria-label]="'Delete ' + modelTitle(m.name)">
              <span>Delete {{ size(m.size_bytes) }}?</span>
              <button type="button" class="ui-btn ui-btn--danger" (click)="deleteSummary(m)" [disabled]="busy()">Delete</button>
              <button type="button" class="ui-btn ui-btn--quiet" data-cancel (click)="closeDelete()">Cancel</button>
            </span>
          } @else if (m.installed) {
            @if (canUse && !m.selected) {
              <button type="button" class="ui-btn ui-btn--main" (click)="useSummary(m)" [disabled]="busy()">Use this model</button>
            }
            <button type="button" class="ui-btn ui-btn--quiet" [attr.data-delete]="'summary:' + m.name" (click)="askDelete('summary:' + m.name)"
              [disabled]="busy()" [attr.aria-label]="'Delete ' + modelTitle(m.name)">Delete</button>
          } @else if (m.in_catalog) {
            <button type="button" class="ui-btn" (click)="downloadSummary(m)" [disabled]="busy() || downloading()"
              [attr.aria-label]="(m.in_ollama ? 'Copy ' : 'Download ') + modelTitle(m.name) + ', ' + size(m.size_bytes)">{{ m.in_ollama ? 'Copy' : 'Download' }}</button>
          }
        </div>
      </li>
    </ng-template>

    <ng-template #bar let-p let-name="name">
      <div class="progress">
        <div class="lm-progress" role="progressbar" [attr.aria-label]="'Download of ' + name" aria-valuemin="0" aria-valuemax="100"
          [attr.aria-valuenow]="percent(p)"><span [style.width.%]="percent(p)"></span></div>
        <p class="progress__text" role="status">
          @if (p.total_bytes > 0) {<strong>{{ percent(p) }} %</strong> · {{ size(p.done_bytes) }} of {{ size(p.total_bytes) }}}
          @if (p.message) { · {{ p.message }}}
        </p>
      </div>
    </ng-template>
  `,
  imports: [NgTemplateOutlet],
  styles: `
    /* The three models that the app uses now, always at the top. */
    .now { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); margin: 0 0 18px; border: 1px solid var(--lm-border);
      border-radius: var(--lm-radius-md); background: var(--lm-raised); }
    .now__cell { padding: 8px 14px; min-width: 0; }
    .now__cell + .now__cell { border-left: 1px solid var(--lm-border); }
    .now dt { font: var(--lm-text-small); color: var(--lm-text-2); }
    .now dd { margin: 0; font: var(--lm-text-heading); overflow-wrap: anywhere; }
    .now__cell--none dd { color: var(--lm-warn-text); }
    .blocks { display: grid; grid-template-columns: minmax(0, 1fr); gap: 24px 28px; align-items: start; }
    @container page (min-width: 1000px) {
      .blocks { grid-template-columns: repeat(2, minmax(0, 1fr)); grid-template-rows: auto 1fr; }
      .block--summary { grid-column: 2; grid-row: 1 / span 2; }
    }
    .block { min-width: 0; }
    .block__title { margin: 0 0 4px; font: var(--lm-text-heading); }
    .block__intro { margin: 0 0 8px; color: var(--lm-text-2); }
    .warn { display: flex; flex-wrap: wrap; gap: 8px 14px; align-items: center; justify-content: space-between; margin: 0 0 12px;
      padding: 10px 14px; border-radius: var(--lm-radius-md); background: var(--lm-warn-soft); color: var(--lm-warn-text); }
    .rows { list-style: none; margin: 0; padding: 0; border: 1px solid var(--lm-border); border-radius: var(--lm-radius-md); }
    .row { display: flex; flex-wrap: wrap; gap: 6px 16px; align-items: center; justify-content: space-between; padding: 7px 8px 7px 14px; }
    .row + .row { border-top: 1px solid var(--lm-border); }
    .row__text { flex: 1 1 300px; min-width: 0; }
    .row__name { display: flex; flex-wrap: wrap; align-items: center; gap: 0 8px; margin: 0; font: var(--lm-text-body); font-weight: 600; }
    .row__meta { font: var(--lm-text-small); font-weight: 400; color: var(--lm-text-2); }
    .row__note { margin: 1px 0 0; font: var(--lm-text-small); color: var(--lm-text-2); }
    .row__actions { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
    .tag { padding: 0 7px; border-radius: var(--lm-radius-pill); background: var(--lm-accent-soft); color: var(--lm-accent-text);
      font: var(--lm-text-label); font-weight: 600; }
    .tag--on { background: var(--lm-accent); color: var(--lm-on-accent); }
    .tag--warn { background: var(--lm-warn-soft); color: var(--lm-warn-text); }
    .ui-btn--danger { border-color: transparent; background: var(--lm-rec); color: var(--lm-on-accent); font-weight: 600; }
    .ui-btn--danger:hover:not(:disabled) { background: var(--lm-rec); box-shadow: inset 0 0 0 40px rgb(0 0 0 / 0.1); }
    .confirm { display: inline-flex; flex-wrap: wrap; gap: 6px; align-items: center; }
    .progress { margin-top: 8px; display: grid; gap: 4px; }
    .progress__text { margin: 0; font: var(--lm-text-small); color: var(--lm-text-2); }
    .shared { display: flex; flex-wrap: wrap; gap: 8px 16px; align-items: center; justify-content: space-between; margin-top: 10px; }
    .shared p { margin: 0; flex: 1 1 320px; font: var(--lm-text-small); color: var(--lm-text-2); }
    .folder { margin: 8px 0 0; font: var(--lm-text-small); color: var(--lm-text-3); overflow-wrap: anywhere; }
    .own { display: flex; flex-wrap: wrap; gap: 8px 16px; align-items: center; justify-content: space-between; margin-top: 10px; }
    .own p { margin: 0; flex: 1 1 320px; font: var(--lm-text-small); color: var(--lm-text-2); }
  `,
})
export class ModelsPage {
  private readonly backend = inject(Backend);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private readonly injector = inject(Injector);

  protected readonly size = size;
  protected readonly modelTitle = modelTitle;
  protected readonly speech = signal<SpeechModels | null>(null);
  protected readonly summary = signal<SummaryModels | null>(null);
  /** The running download (from the progress events). */
  protected readonly download = signal<DownloadProgress | null>(null);
  /** The last failed download or action, by section. */
  protected readonly errors = signal<Partial<Record<Kind, string>>>({});
  protected readonly busy = signal(false);
  /** The row that asks "Delete?": `speech:<id>`, `summary:<name>` or `shared`. */
  protected readonly confirming = signal<string | null>(null);

  protected readonly downloading = computed(() => {
    const d = this.download();
    return !!d && !d.finished;
  });
  protected readonly speechReady = computed(() => {
    const s = this.speech();
    return !!s && s.shared_installed && s.models.some((m) => m.selected && m.installed);
  });
  protected readonly anySpeech = computed(() => !!this.speech()?.models.some((m) => m.installed));
  /** The installed speech model whose download also gets the shared parts. */
  protected readonly sharedOwner = computed(() => {
    const models = this.speech()?.models ?? [];
    return models.find((m) => m.installed && m.selected) ?? models.find((m) => m.installed) ?? null;
  });
  /** The model in use is the first row, then the installed ones. */
  protected readonly speechRows = computed(() => order(this.speech()?.models ?? []));
  protected readonly summaryRows = computed(() => order(this.summary()?.models ?? []));

  /** The strip at the top of the page. */
  protected readonly inUse = computed(() => {
    const speech = this.speech()?.models.find((m) => m.selected);
    const s = this.summary();
    const summary = s?.models.find((m) => m.selected);
    return [
      { use: 'Speech to text', name: speech?.name ?? '–', ready: !this.speech() || this.speechReady() },
      { use: 'Summaries', name: modelTitle(summary?.name ?? '–'), ready: !s || !!summary?.installed },
      { use: 'Search by meaning', name: modelTitle(s?.search.name || '–'), ready: !s || s.search.installed },
    ];
  });

  protected readonly summaryReady = computed(() => !!this.summary()?.models.some((m) => m.selected && m.installed));

  constructor() {
    void this.loadSpeech();
    void this.loadSummary();
    if (!this.backend.available) return;
    void this.backend.currentDownload().then((d) => d && this.download.set(d));
    const subs = [
      this.backend.on('model_download_progress', (p) => this.onProgress(p)),
      this.backend.on('models_changed', () => {
        void this.loadSpeech();
        void this.loadSummary();
      }),
    ];
    inject(DestroyRef).onDestroy(() => subs.forEach((s) => void s.then((f) => f())));
  }

  protected progressFor(kind: Kind, target: string): DownloadProgress | null {
    const d = this.download();
    return d && !d.finished && d.kind === kind && d.target === target ? d : null;
  }

  protected errorFor(kind: Kind): string | undefined {
    return this.errors()[kind];
  }

  protected percent(p: DownloadProgress): number {
    return p.total_bytes > 0 ? Math.min(100, Math.floor((p.done_bytes / p.total_bytes) * 100)) : 0;
  }

  private setError(kind: Kind, e: unknown): void {
    this.errors.update((x) => ({ ...x, [kind]: e === null ? undefined : String(e) }));
  }

  private onProgress(p: DownloadProgress): void {
    this.download.set(p);
    if (p.finished) {
      const kind = p.kind === 'summary' ? 'summary' : 'speech';
      this.setError(kind, p.error ?? null);
      void (kind === 'speech' ? this.loadSpeech() : this.loadSummary());
    }
  }

  protected async loadSpeech(): Promise<void> {
    if (!this.backend.available) return;
    try {
      this.speech.set(await this.backend.listSpeechModels());
    } catch (e) {
      this.setError('speech', e);
    }
  }

  protected async loadSummary(): Promise<void> {
    if (!this.backend.available) return;
    try {
      this.summary.set(await this.backend.listSummaryModels());
    } catch (e) {
      this.setError('summary', e);
    }
  }

  /** Shows "Delete?" in a row. The focus goes to Cancel, the safe choice. */
  protected askDelete(key: string): void {
    this.confirming.set(key);
    this.focus((el) => el.hasAttribute('data-cancel'));
  }

  /** Hides "Delete?". The focus goes back to the Delete button of the row. */
  protected closeDelete(): void {
    const key = this.confirming();
    this.confirming.set(null);
    this.focus((el) => el.getAttribute('data-delete') === key);
  }

  private focus(match: (el: HTMLElement) => boolean): void {
    const find = () => [...this.host.nativeElement.querySelectorAll<HTMLElement>('button')].find(match)?.focus();
    afterNextRender({ read: find }, { injector: this.injector });
  }

  /** Runs an action, shows its error in the section, and turns off "Delete?". */
  private async act(kind: Kind, work: () => Promise<void>): Promise<void> {
    this.busy.set(true);
    this.setError(kind, null);
    try {
      await work();
      this.confirming.set(null);
    } catch (e) {
      this.setError(kind, e);
    } finally {
      this.busy.set(false);
    }
  }

  protected downloadSpeech(m: SpeechModelInfo): void {
    void this.act('speech', async () => {
      this.download.set(this.started('speech', m.id, m.name));
      await this.backend.downloadSpeechModel(m.id);
    }).then(() => this.clearIfFailed());
  }

  protected useSpeech(m: SpeechModelInfo): void {
    void this.act('speech', async () => this.speech.set(await this.backend.selectSpeechModel(m.id as AsrModel)));
  }

  protected deleteSpeech(m: SpeechModelInfo): void {
    void this.act('speech', async () => this.speech.set(await this.backend.deleteSpeechModel(m.id)));
  }

  protected deleteShared(): void {
    void this.act('speech', async () => this.speech.set(await this.backend.deleteSpeechSharedParts()));
  }

  protected downloadSummary(m: SummaryModelInfo): void {
    void this.act('summary', async () => {
      this.download.set(this.started('summary', m.name, modelTitle(m.name)));
      await this.backend.downloadSummaryModel(m.name);
    }).then(() => this.clearIfFailed());
  }

  protected openOwnFolder(): void {
    void this.act('summary', () => this.backend.openOwnModelsFolder());
  }

  protected useSummary(m: SummaryModelInfo): void {
    void this.act('summary', async () => this.summary.set(await this.backend.selectSummaryModel(m.name)));
  }

  protected deleteSummary(m: SummaryModelInfo): void {
    void this.act('summary', async () => this.summary.set(await this.backend.deleteSummaryModel(m.name)));
  }

  protected cancel(): void {
    void this.backend.cancelDownload();
  }

  /** A progress row at once, before the first event arrives. */
  private started(kind: Kind, target: string, name: string): DownloadProgress {
    return { kind, target, model: name, file: '', done_bytes: 0, total_bytes: 0, message: 'Starting the download…', finished: false, error: null };
  }

  /** The command refused to start: remove the "Starting" row. */
  private clearIfFailed(): void {
    const d = this.download();
    const failed = d && !d.finished && d.message === 'Starting the download…' && Object.values(this.errors()).some(Boolean);
    if (failed) this.download.set(null);
  }
}
