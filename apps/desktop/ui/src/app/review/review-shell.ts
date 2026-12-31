import { Component, DestroyRef, computed, inject, signal } from '@angular/core';
import { Router, RouterLink, RouterLinkActive, RouterOutlet } from '@angular/router';

import { Backend } from '../core/backend';
import { Directory } from '../core/directory';
import type { AppStatus, MeetingProcessed, RecordingLevels } from '../core/generated/types';
import { SoundMeters } from './sound-meters';
import { clock, isUnknown } from './speakers';

/** The main window: the sidebar (sections, recording area) and the page. */
@Component({
  selector: 'lm-review-shell',
  imports: [RouterOutlet, RouterLink, RouterLinkActive, SoundMeters],
  templateUrl: './review-shell.html',
  styleUrl: './review-shell.css',
})
export class ReviewShell {
  private readonly backend = inject(Backend);
  private readonly dir = inject(Directory);
  private readonly router = inject(Router);

  /** `d` is the path of a 24 × 24 line icon. */
  protected readonly sections = [
    { path: '/meetings', label: 'Meetings', d: 'M6 3h9l4 4v14H6z M14 3v5h5 M9 12h7 M9 16h5' },
    { path: '/search', label: 'Search', d: 'M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13z M20 20l-4.8-4.8' },
    { path: '/ask', label: 'Ask', d: 'M4 5h16v11H10l-5 4v-4H4z M9 10h6' },
    { path: '/actions', label: 'Action items', d: 'M4 7l2 2 3.5-3.5 M12.5 7.5H20 M4 16l2 2 3.5-3.5 M12.5 16.5H20' },
    {
      path: '/people',
      label: 'People',
      d: 'M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z M3 20c0-3.3 2.7-6 6-6s6 2.7 6 6 M16 4.6a3.5 3.5 0 0 1 0 6.3 M18 14.5c1.8.9 3 2.8 3 5.5',
    },
    { path: '/models', label: 'Models', d: 'M12 3l8 4.5v9L12 21l-8-4.5v-9z M4 7.5l8 4.5 8-4.5 M12 12v9' },
    { path: '/preferences', label: 'Settings', d: 'M4 7h9 M17 7h3 M15 5v4 M4 17h3 M11 17h9 M9 15v4' },
  ];

  /** Voices without a name, in all meetings (the badge of People). */
  protected readonly unknownVoices = computed(() => {
    const names = new Set<string>();
    for (const m of this.dir.meetings()) for (const s of m.speakers) if (isUnknown(s)) names.add(s);
    return names.size;
  });

  protected readonly status = signal<AppStatus | null>(null);
  protected readonly now = signal(Date.now());
  protected readonly busy = signal(false);
  protected readonly problem = signal<string | null>(null);

  /** The sound levels of the running recording. */
  protected readonly levels = signal<RecordingLevels | null>(null);
  /** A meeting that is ready and has voices without a name. */
  protected readonly toName = signal<MeetingProcessed | null>(null);

  protected readonly mode = computed(() => this.status()?.recording.state ?? 'idle');

  /** The badge of Models: a speech model is missing, or summaries cannot run (no summary model). */
  protected readonly modelBadge = computed(() => {
    const s = this.status();
    if (!s) return null;
    if (s.missing_models.length > 0) return { text: 'Missing', label: 'No speech model is installed' };
    return s.summary_problem ? { text: 'Not ready', label: s.summary_problem } : null;
  });

  /** Processing that runs now: from the recording state, or beside a new recording. */
  protected readonly progress = computed(() => {
    const st = this.status();
    const r = st?.recording;
    if (r?.state === 'processing') return { lm_id: r.lm_id, step: r.step, percent: r.percent };
    return st?.processing ?? null;
  });

  /** True while a recording runs and an earlier meeting waits for it to stop. */
  protected readonly waiting = computed(() => this.mode() === 'recording' && !!this.progress());

  protected readonly progressTitle = computed(() => {
    const p = this.progress();
    return p ? (this.dir.meetings().find((m) => m.lm_id === p.lm_id)?.title ?? 'The meeting') : '';
  });

  /** "Summary", and "step 3 of 5". Diarize and speakers are one step for the user. */
  protected readonly stepInfo = computed(() => {
    const step = this.progress()?.step ?? '';
    const steps: Record<string, [string, number]> = {
      transcribe: ['Speech to text', 1],
      diarize: ['Find speakers', 2],
      speakers: ['Find speakers', 2],
      summary: ['Summary', 3],
      notes: ['Notes', 4],
      index: ['Index', 5],
      done: ['Done', 5],
      waiting: ['Waiting', 0],
    };
    const [name, n] = steps[step] ?? [step, 0];
    return { name, of: n ? `step ${n} of 5` : '' };
  });

  protected readonly timer = computed(() => {
    const r = this.status()?.recording;
    if (r?.state !== 'recording') return '00:00';
    return clock(this.now() - Date.parse(r.started_at));
  });

  protected readonly line = computed(() => {
    const r = this.status()?.recording;
    switch (r?.state) {
      case 'recording':
        return r.title;
      case 'processing':
        return `Processing ${r.percent} %`;
      case 'waiting_for_consent':
        return 'A meeting waits for your answer';
      case 'error':
        return r.message;
      default:
        return this.status()?.needs_setup ? 'Finish the setup in Settings' : 'Ready to record';
    }
  });

  constructor() {
    const tick = setInterval(() => {
      this.now.set(Date.now());
      void this.poll();
    }, 1000);
    inject(DestroyRef).onDestroy(() => clearInterval(tick));
    void this.poll();
    void this.dir.refresh();
    if (this.backend.available) {
      const subs = [
        this.backend.on('vault_changed', () => void this.dir.refresh()),
        this.backend.on('meeting_processed', (m) => {
          void this.dir.refresh();
          if (m.unknown_voices > 0) this.toName.set(m);
        }),
        this.backend.on('recording_levels', (l) => this.levels.set(l)),
        this.backend.on('recording_state_changed', () => this.levels.set(null)),
        // Without a time, the link asks for the names of the voices.
        this.backend.on('open_meeting', (t) => {
          if (this.toName()?.lm_id === t.lm_id) this.toName.set(null);
          void this.router.navigate(['/meetings', t.lm_id], { queryParams: t.at_ms === null ? { names: 1 } : { t: t.at_ms } });
        }),
        // Only known pages: the event comes from the app, but keep the router safe.
        this.backend.on('navigate', (page) => {
          if (this.sections.some((s) => s.path === `/${page}`)) void this.router.navigate([`/${page}`]);
        }),
      ];
      inject(DestroyRef).onDestroy(() => subs.forEach((s) => void s.then((f) => f())));
    }
  }

  private async poll(): Promise<void> {
    if (!this.backend.available) return;
    try {
      this.status.set(await this.backend.getStatus());
    } catch {
      /* the next poll tries again */
    }
  }

  protected nameVoices(m: MeetingProcessed): void {
    this.toName.set(null);
    void this.router.navigate(['/meetings', m.lm_id], { queryParams: { names: 1 } });
  }

  protected async toggle(): Promise<void> {
    this.busy.set(true);
    this.problem.set(null);
    try {
      if (this.mode() === 'recording') await this.backend.stopRecording();
      else await this.backend.startRecording();
      await this.poll();
    } catch (e) {
      this.problem.set(String(e));
    } finally {
      this.busy.set(false);
    }
  }
}
