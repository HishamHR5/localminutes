import { Service, inject } from '@angular/core';

import { Backend } from './backend';
import type { ActionItemInfo } from './generated/types';

/** What the user can change in an action item. Empty text: no owner, no date. */
export interface TaskDraft {
  task: string;
  owner: string;
  /** `YYYY-MM-DD` */
  due: string;
}

export function sameTask(a: ActionItemInfo, b: ActionItemInfo): boolean {
  return a.lm_id === b.lm_id && a.ai_id === b.ai_id;
}

/** Changes action items in the meeting notes. Each call returns the item as it is in the note now. */
@Service()
export class Tasks {
  private readonly backend = inject(Backend);

  async setDone(item: ActionItemInfo, done: boolean): Promise<ActionItemInfo> {
    await this.backend.setActionDone(item.lm_id, item.ai_id, done);
    return { ...item, done };
  }

  delete(item: ActionItemInfo): Promise<void> {
    return this.backend.deleteAction(item.lm_id, item.ai_id);
  }

  restore(item: ActionItemInfo): Promise<void> {
    return this.backend.restoreAction(item.lm_id, item.ai_id);
  }

  async save(item: ActionItemInfo, draft: TaskDraft): Promise<ActionItemInfo> {
    await this.backend.editAction(item.lm_id, item.ai_id, draft.task, draft.owner || null, draft.due || null);
    // The app can write the name in a different form (an alias becomes the person): read it again.
    const all = await this.backend.listActionItems(null, false);
    return all.find((a) => sameTask(a, item)) ?? item;
  }
}
