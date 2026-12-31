import { Component, ElementRef, afterNextRender, input, linkedSignal, output, viewChild } from '@angular/core';
import { FormField, form, required } from '@angular/forms/signals';

import type { ActionItemInfo, PersonItem } from '../core/generated/types';
import type { TaskDraft } from '../core/tasks';

let nextId = 0;

/** The form to change one action item: text, owner and due date. */
@Component({
  selector: 'lm-task-editor',
  imports: [FormField],
  host: { '(keydown.escape)': 'cancelled.emit()' },
  template: `
    <form class="editor" (submit)="$event.preventDefault(); save()">
      <label class="lm-field wide">
        <span class="lm-field__label">Task</span>
        <input #task class="lm-input" type="text" autocomplete="off" [formField]="f.task" />
      </label>
      <label class="lm-field">
        <span class="lm-field__label">Owner</span>
        <input class="lm-input" type="text" autocomplete="off" spellcheck="false" placeholder="Nobody" [attr.list]="listId" [formField]="f.owner" />
      </label>
      <datalist [id]="listId">
        @for (p of people(); track p.lm_person_id) {<option [value]="p.name"></option>}
      </datalist>
      <label class="lm-field">
        <!-- WebKit shows today in gray when there is no date. -->
        <span class="lm-field__label">Due date{{ f.due().value() ? '' : ' (none)' }}</span>
        <input class="lm-input" type="date" [formField]="f.due" />
      </label>
      <div class="buttons">
        <button type="submit" class="lm-btn lm-btn--main" [disabled]="busy() || !f().valid()">{{ busy() ? 'Saving…' : 'Save task' }}</button>
        <button type="button" class="lm-btn" [disabled]="busy()" (click)="cancelled.emit()">Cancel</button>
      </div>
      @if (error(); as e) {<p class="lm-alert wide" role="alert">{{ e }}</p>}
    </form>
  `,
  styles: `
    :host { display: block; }
    .editor {
      display: grid;
      grid-template-columns: minmax(0, 1fr) 150px auto;
      gap: 10px;
      align-items: end;
      padding: 12px;
      border: 1px solid var(--lm-border);
      border-radius: var(--lm-radius-md);
      background: var(--lm-raised);
    }
    .wide { grid-column: 1 / -1; }
    .buttons { display: flex; gap: 8px; }
    .lm-field { min-width: 0; }
  `,
})
export class TaskEditor {
  readonly item = input.required<ActionItemInfo>();
  readonly people = input<readonly PersonItem[]>([]);
  readonly busy = input(false);
  readonly error = input<string | null>(null);
  readonly saved = output<TaskDraft>();
  readonly cancelled = output<void>();

  protected readonly listId = `task-people-${nextId++}`;
  private readonly taskEl = viewChild.required<ElementRef<HTMLInputElement>>('task');

  private readonly model = linkedSignal<TaskDraft>(() => {
    const a = this.item();
    return { task: a.task, owner: a.owner ?? '', due: a.due ?? '' };
  });
  protected readonly f = form(this.model, (p) => {
    required(p.task);
  });

  constructor() {
    afterNextRender(() => this.taskEl().nativeElement.focus());
  }

  protected save(): void {
    const { task, owner, due } = this.model();
    if (this.busy() || !task.trim()) return;
    this.saved.emit({ task: task.trim(), owner: owner.trim(), due });
  }
}
