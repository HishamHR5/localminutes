import { Component, Injector, afterNextRender, computed, inject, signal } from '@angular/core';
import { Router } from '@angular/router';

import { Backend } from '../core/backend';
import { Directory } from '../core/directory';
import type { ActionItemInfo, PersonItem } from '../core/generated/types';
import { parseInline } from '../core/markdown';
import { plainLinks } from '../core/plaintext';
import { type TaskDraft, Tasks, sameTask } from '../core/tasks';
import { InlineText } from './inline-text';
import { isUnknown } from './speakers';
import { TaskEditor } from './task-editor';

/** All action items from all meetings. */
@Component({
  selector: 'lm-actions-page',
  imports: [InlineText, TaskEditor],
  template: `
    <header class="ui-top" data-tauri-drag-region="deep">
      <h1>Action items</h1>
      <p>The tasks from all meetings. The app writes each change to the meeting note.</p>
    </header>
    <div class="ui-page">
      <div class="bar">
        <div class="ui-segmented" role="group" aria-label="Show">
          <button type="button" [attr.aria-pressed]="openOnly()" (click)="openOnly.set(true); load()">Open</button>
          <button type="button" [attr.aria-pressed]="!openOnly()" (click)="openOnly.set(false); load()">All</button>
        </div>
        <label class="owner">Person
          <select class="ui-input" [value]="owner()" (change)="owner.set($any($event.target).value); load()">
            <option value="">Everyone</option>
            @for (o of owners(); track o) {<option [value]="o">{{ o }}</option>}
          </select>
        </label>
      </div>
      @if (problem(); as p) {<p class="ui-problem" role="alert">{{ p }}</p>}
      <div class="ui-columns">
        @for (g of groups(); track g.first.lm_id) {
          <section class="group" [attr.aria-labelledby]="'m-' + g.first.lm_id">
            <div class="group__head">
              <h2 class="group__title" [id]="'m-' + g.first.lm_id">
                <button type="button" class="from" (click)="openMeeting(g.first)">{{ g.first.meeting_title }}</button>
              </h2>
              <span class="group__date">{{ g.first.date }}</span>
              <button type="button" class="ui-btn ui-btn--quiet small" (click)="openNote(g.first)" [disabled]="!g.first.obsidian_uri"
                [attr.aria-label]="dir.openLabel() + ': ' + g.first.meeting_title">{{ dir.openLabel() }}</button>
            </div>
            <ul class="tasks">
              @for (a of g.items; track a.lm_id + a.ai_id) {
                <li [class.is-done]="a.done">
                  @if (editing() === key(a)) {
                    <lm-task-editor class="edit" [item]="a" [people]="people()" [busy]="busy() === key(a)" [error]="editError()"
                      (saved)="save(a, $event)" (cancelled)="stopEdit(a)" />
                  } @else if (deleted().has(key(a))) {
                  <span class="row-deleted">Deleted: {{ plainLinks(a.task) }}</span>
                  <button type="button" class="ui-btn small" [id]="'undo-' + key(a)" (click)="undoDelete(a)" [disabled]="busy() === key(a)"
                    [attr.aria-label]="'Undo the delete of: ' + plainLinks(a.task)">Undo</button>
                  } @else {
                  <input type="checkbox" class="box" [checked]="a.done" [disabled]="busy() === key(a)" (change)="toggle(a, $any($event.target))"
                    [attr.aria-label]="'Done: ' + a.task" />
                  <div class="body">
                    <div class="task"><lm-inline [content]="parseInline(a.task)" /></div>
                    @if (a.owner || a.due) {
                      <div class="meta">
                        @if (a.owner) {<span>{{ a.owner }}</span>}
                        @if (a.due) {<span class="due">due {{ a.due }}</span>}
                      </div>
                    }
                  </div>
                  <button type="button" class="ui-btn ui-btn--quiet small row-edit" [id]="'edit-' + key(a)" (click)="startEdit(a)" [attr.aria-label]="'Edit: ' + a.task">Edit</button>
                  <button type="button" class="ui-btn ui-btn--quiet row-edit row-delete" [id]="'delete-' + key(a)" (click)="remove(a)" [disabled]="busy() === key(a)"
                    title="Delete task" [attr.aria-label]="'Delete: ' + a.task">
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"
                      stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16 M10 11v6 M14 11v6 M6 7l1 13h10l1-13 M9 7V4h6v3" /></svg>
                  </button>
                  }
                </li>
              }
            </ul>
          </section>
        } @empty {
          <p class="ui-muted">{{ openOnly() ? 'No open action items.' : 'No action items yet.' }}</p>
        }
      </div>
    </div>
  `,
  styles: `
    .bar { display: flex; gap: 18px; align-items: center; margin-bottom: 16px; }
    .owner { display: flex; gap: 8px; align-items: center; color: var(--lm-text-2); font: var(--lm-text-small); font-weight: 600; }
    .owner select { width: auto; }
    .group { container-type: inline-size; min-width: 0; padding: 8px 12px 4px; border: 1px solid var(--lm-border); border-radius: var(--lm-radius-md); }
    .group__head { display: flex; align-items: center; gap: 10px; }
    .group__title { flex: 1; min-width: 0; margin: 0; font: var(--lm-text-heading); }
    .group__date { flex: none; font: var(--lm-text-small); color: var(--lm-text-2); font-variant-numeric: tabular-nums; }
    .group__head .small { margin-right: -10px; }
    .tasks { list-style: none; margin: 4px 0 0; padding: 0; }
    .tasks li { display: flex; gap: 10px; align-items: flex-start; padding: 5px 0; border-top: 1px solid var(--lm-border); }
    /* The task and its owner are on one line, when there is room. */
    .body { flex: 1; min-width: 0; display: flex; gap: 0 14px; padding: 4px 0; }
    .task { flex: 1; min-width: 0; font-size: 14px; line-height: 20px; overflow-wrap: anywhere; }
    .is-done .task { color: var(--lm-text-3); text-decoration: line-through; }
    .meta { flex: none; display: flex; gap: 12px; font: var(--lm-text-small); line-height: 20px; color: var(--lm-text-2); }
    @container (max-width: 519px) { .body { flex-direction: column; } }
    .due { font-family: var(--lm-font-mono); font-variant-numeric: tabular-nums; }
    .from { max-width: 100%; padding: 0; border: 0; background: none; color: var(--lm-text); font: inherit; text-align: left; overflow-wrap: anywhere; cursor: pointer; }
    .from:hover { color: var(--lm-accent-text); text-decoration: underline; text-underline-offset: 3px; }
    .box { flex: none; width: 16px; height: 16px; margin-top: 6px; }
    .edit { flex: 1; min-width: 0; }
    .small { height: 28px; padding: 0 10px; }
  `,
})
export class ActionsPage {
  private readonly backend = inject(Backend);
  protected readonly dir = inject(Directory);
  private readonly router = inject(Router);

  protected readonly openOnly = signal(true);
  protected readonly owner = signal('');
  protected readonly items = signal<ActionItemInfo[]>([]);
  private readonly allOwners = signal<string[]>([]);
  protected readonly problem = signal<string | null>(null);
  protected readonly parseInline = parseInline;
  protected readonly plainLinks = plainLinks;

  private readonly tasks = inject(Tasks);
  private readonly injector = inject(Injector);

  protected readonly owners = computed(() => this.allOwners());

  /** The tasks of each meeting together, in the order of the list. */
  protected readonly groups = computed(() => {
    const groups = new Map<string, { first: ActionItemInfo; items: ActionItemInfo[] }>();
    for (const a of this.items()) {
      const g = groups.get(a.lm_id);
      if (g) g.items.push(a);
      else groups.set(a.lm_id, { first: a, items: [a] });
    }
    return [...groups.values()];
  });

  /** Known people, for the owner suggestions. */
  protected readonly people = signal<PersonItem[]>([]);
  protected readonly editing = signal<string | null>(null);
  protected readonly busy = signal<string | null>(null);
  protected readonly editError = signal<string | null>(null);
  /** Deleted tasks. They keep their row with **Undo** until the next load. */
  protected readonly deleted = signal<ReadonlySet<string>>(new Set());

  protected key(a: ActionItemInfo): string {
    return `${a.lm_id}-${a.ai_id}`;
  }

  constructor() {
    void this.load();
    void this.loadOwners();
    if (this.backend.available) {
      void this.backend
        .listPeople()
        .then((p) => this.people.set(p.filter((x) => !isUnknown(x.name))))
        .catch(() => undefined);
    }
  }

  private async loadOwners(): Promise<void> {
    if (!this.backend.available) return;
    try {
      const all = await this.backend.listActionItems(null, false);
      this.allOwners.set([...new Set(all.map((a) => a.owner).filter((o): o is string => !!o))].sort());
    } catch {
      /* `load` shows the problem */
    }
  }

  private replace(item: ActionItemInfo): void {
    this.items.update((list) => list.map((a) => (sameTask(a, item) ? item : a)));
  }

  /** A task that you tick stays in the list until the next load, so you can open it again. */
  protected async toggle(a: ActionItemInfo, box: HTMLInputElement): Promise<void> {
    this.busy.set(this.key(a));
    this.problem.set(null);
    try {
      this.replace(await this.tasks.setDone(a, box.checked));
    } catch (e) {
      box.checked = a.done;
      this.problem.set(String(e));
    } finally {
      this.busy.set(null);
    }
  }

  protected remove(a: ActionItemInfo): Promise<void> {
    return this.setDeleted(a, true);
  }

  protected undoDelete(a: ActionItemInfo): Promise<void> {
    return this.setDeleted(a, false);
  }

  private async setDeleted(a: ActionItemInfo, gone: boolean): Promise<void> {
    const key = this.key(a);
    this.busy.set(key);
    this.problem.set(null);
    try {
      await (gone ? this.tasks.delete(a) : this.tasks.restore(a));
      this.deleted.update((s) => (gone ? new Set([...s, key]) : new Set([...s].filter((k) => k !== key))));
      afterNextRender(() => document.getElementById(`${gone ? 'undo' : 'delete'}-${key}`)?.focus(), { injector: this.injector });
    } catch (e) {
      this.problem.set(String(e));
    } finally {
      this.busy.set(null);
    }
  }

  protected startEdit(a: ActionItemInfo): void {
    this.problem.set(null);
    this.editError.set(null);
    this.editing.set(this.key(a));
  }

  /** Closes the form. The focus goes back to the Edit button. */
  protected stopEdit(a: ActionItemInfo): void {
    if (this.busy()) return;
    this.editing.set(null);
    afterNextRender(() => document.getElementById(`edit-${this.key(a)}`)?.focus(), { injector: this.injector });
  }

  protected async save(a: ActionItemInfo, draft: TaskDraft): Promise<void> {
    this.busy.set(this.key(a));
    this.editError.set(null);
    try {
      this.replace(await this.tasks.save(a, draft));
      this.busy.set(null);
      this.stopEdit(a);
      await this.loadOwners();
    } catch (e) {
      this.editError.set(String(e));
    } finally {
      this.busy.set(null);
    }
  }

  protected async load(): Promise<void> {
    if (!this.backend.available) return;
    try {
      this.items.set(await this.backend.listActionItems(this.owner() || null, this.openOnly()));
      this.deleted.set(new Set());
      this.problem.set(null);
    } catch (e) {
      this.problem.set(String(e));
    }
  }

  protected openMeeting(a: ActionItemInfo): void {
    void this.router.navigate(['/meetings', a.lm_id]);
  }

  protected openNote(a: ActionItemInfo): void {
    if (a.obsidian_uri) void this.backend.openObsidianLink(a.obsidian_uri);
  }
}
