import { Component, computed, input } from '@angular/core';

import type { RecordingLevels } from '../core/generated/types';

/** The width of the level bar: -50 dBFS is empty, 0 dBFS is full. */
export function levelPercent(peak: number): number {
  if (peak <= 0) return 0;
  return Math.round(Math.min(1, Math.max(0, (20 * Math.log10(peak) + 50) / 50)) * 100);
}

/** The sound levels of the two tracks while a recording runs. */
@Component({
  selector: 'lm-sound-meters',
  template: `
    @for (r of rows(); track r.label) {
      <div class="row">
        <span class="label" [id]="'level-' + r.label">{{ r.label }}</span>
        <span class="bar" role="meter" [attr.aria-labelledby]="'level-' + r.label" aria-valuemin="0" aria-valuemax="100"
          [attr.aria-valuenow]="r.percent" [attr.aria-valuetext]="r.heard ? r.percent + ' percent' : 'No sound yet'"
          [class.is-silent]="!r.heard"><span class="fill" [style.width.%]="r.percent"></span></span>
      </div>
    }
  `,
  styles: `
    :host { display: grid; gap: 6px; width: 100%; }
    .row { display: grid; grid-template-columns: 44px minmax(0, 1fr); gap: 8px; align-items: center; }
    .label { font: var(--lm-text-label); font-weight: 400; color: var(--lm-text); }
    .bar { height: 6px; border-radius: 3px; background: var(--lm-bg); box-shadow: inset 0 0 0 1px var(--lm-control); overflow: hidden; }
    .bar.is-silent { box-shadow: inset 0 0 0 1px var(--lm-warn-text); }
    .fill { display: block; height: 100%; border-radius: 3px; background: var(--lm-ok); transition: width 160ms linear; }
    @media (prefers-reduced-motion: reduce) { .fill { transition: none; } }
    @media (max-width: 1099px) {
      .row { grid-template-columns: minmax(0, 1fr); gap: 2px; }
      .label { text-align: center; }
    }
  `,
})
export class SoundMeters {
  readonly levels = input.required<RecordingLevels>();

  protected readonly rows = computed(() => {
    const l = this.levels();
    return [
      { label: 'Others', percent: levelPercent(l.others), heard: l.others_heard },
      { label: 'Me', percent: levelPercent(l.me), heard: l.me_heard },
    ];
  });
}
