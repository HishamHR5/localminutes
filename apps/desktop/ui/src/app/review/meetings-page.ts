import { Component, DestroyRef, ElementRef, Injector, afterNextRender, computed, effect, inject, input, signal, untracked, viewChild } from '@angular/core';
import { Router } from '@angular/router';

import { Backend } from '../core/backend';
import { Directory } from '../core/directory';
import type { ActionItemInfo, MeetingDetail, MeetingItem, PersonItem, TranscriptLine } from '../core/generated/types';
import { parseInline, parseMarkdown, splitEmpty } from '../core/markdown';
import { type TaskDraft, Tasks, sameTask } from '../core/tasks';
import { InlineText } from './inline-text';
import { clock, isUnknown, speakerColors } from './speakers';
import { TaskEditor } from './task-editor';
import { copyText, plainLinks, summaryText, transcriptText } from '../core/plaintext';

interface Day {
  date: string;
  label: string;
  meetings: MeetingItem[];
}

/** The list width that the user chose (px). */
const LIST_KEY = 'lm-list-width';

const DAY = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });

function dayLabel(date: string): string {
  const d = new Date(`${date}T12:00:00`);
  return Number.isNaN(d.getTime()) ? date : DAY.format(d);
}

function savedListWidth(min: number, max: number): number | null {
  try {
    const w = Number(localStorage.getItem(LIST_KEY));
    return w >= min && w <= max ? w : null;
  } catch {
    return null;
  }
}

/** Meetings: the list on the left, the selected meeting on the right. */
@Component({
  selector: 'lm-meetings-page',
  imports: [InlineText, TaskEditor],
  templateUrl: './meetings-page.html',
  styleUrl: './meetings-page.css',
  host: { '[style.--list]': "listWidth() === null ? null : listWidth() + 'px'" },
})
export class MeetingsPage {
  private readonly backend = inject(Backend);
  private readonly router = inject(Router);
  protected readonly dir = inject(Directory);

  /** Route parameters (component input binding). */
  readonly id = input<string>();
  /** Start time in ms (`localminutes://open` links, search results). */
  readonly t = input<string>();
  /** A transcript line id such as `t-0005` (citations). */
  readonly block = input<string>();
  /** Set: show the card for the voices without a name. */
  readonly names = input<string>();

  protected readonly filter = signal('');
  protected readonly detail = signal<MeetingDetail | null>(null);
  protected readonly lines = signal<TranscriptLine[]>([]);
  protected readonly loadError = signal<string | null>(null);
  protected readonly tab = signal<'summary' | 'actions' | 'transcript'>('summary');

  /** Tab pattern (WAI-ARIA): arrows, Home and End move between the tabs and select them. */
  protected onTabKey(event: KeyboardEvent): void {
    const order = ['summary', 'actions', 'transcript'] as const;
    const at = order.indexOf(this.tab());
    const next =
      event.key === 'ArrowRight' ? (at + 1) % order.length
      : event.key === 'ArrowLeft' ? (at + order.length - 1) % order.length
      : event.key === 'Home' ? 0
      : event.key === 'End' ? order.length - 1
      : -1;
    if (next < 0) return;
    event.preventDefault();
    this.tab.set(order[next]);
    const tabs = (event.currentTarget as HTMLElement).parentElement?.querySelectorAll<HTMLElement>('[role="tab"]');
    tabs?.[next]?.focus();
  }
  /** Text to find in the transcript (an empty text shows all lines). */
  protected readonly find = signal('');
  /** Action items: only the open ones, or all. */
  protected readonly actionFilter = signal<'open' | 'all'>('all');
  /** The card for the voices without a name is hidden for this meeting ("Not now"). */
  protected readonly whoHidden = signal(false);
  /** Narrow window: the list in the card is open. A wide window always shows the list. */
  protected readonly whoOpen = signal(false);
  protected readonly showWho = computed(() => this.unknown().length > 0 && !this.whoHidden());
  /** The side column repeats the action items, but not on their own tab. */
  protected readonly showSideTasks = computed(() => this.tab() !== 'actions' && this.actions().length > 0);
  /** Playback speed of both tracks. */
  protected readonly speed = signal(1);
  protected readonly myName = signal('');

  // Player state.
  protected readonly playing = signal(false);
  protected readonly position = signal(0);
  protected readonly audioDuration = signal(0);
  protected readonly following = signal(false);
  /** The time under the pointer during a drag on the bar (ms). The audio jumps there at the end of the drag. */
  protected readonly scrub = signal<number | null>(null);
  /** The time under the pointer without a drag (ms). */
  protected readonly hover = signal<number | null>(null);
  /** The time that the bar shows. */
  protected readonly shown = computed(() => this.scrub() ?? this.position());
  /** The label with the time under the pointer (an object, because 0 ms is also a time). */
  protected readonly tip = computed(() => {
    const ms = this.scrub() ?? this.hover();
    return ms === null ? null : { ms };
  });

  private readonly othersEl = viewChild<ElementRef<HTMLAudioElement>>('others');
  private readonly meEl = viewChild<ElementRef<HTMLAudioElement>>('me');
  private readonly transcriptEl = viewChild<ElementRef<HTMLElement>>('transcript');
  private readonly cancelDeleteEl = viewChild<ElementRef<HTMLButtonElement>>('cancelBtn');
  private readonly deleteBtnEl = viewChild<ElementRef<HTMLButtonElement>>('deleteBtn');

  protected readonly clock = clock;
  protected readonly isUnknown = isUnknown;
  protected readonly parseInline = parseInline;

  protected readonly days = computed<Day[]>(() => {
    const q = this.filter().trim().toLowerCase();
    const days: Day[] = [];
    for (const m of this.dir.meetings()) {
      if (q && !`${m.title} ${m.date} ${m.speakers.join(' ')}`.toLowerCase().includes(q)) continue;
      let day = days.at(-1);
      if (day?.date !== m.date) {
        day = { date: m.date, label: dayLabel(m.date), meetings: [] };
        days.push(day);
      }
      day.meetings.push(m);
    }
    return days;
  });

  protected readonly summary = computed(() => splitEmpty(parseMarkdown(this.detail()?.summary ?? '')));

  protected readonly colors = computed(() => {
    const d = this.detail();
    const names = [...(d?.meeting.speakers ?? []), ...this.lines().map((l) => l.speaker)];
    return speakerColors(names, this.myName());
  });

  protected readonly speakers = computed(() => [...this.colors().keys()]);

  /** The names under the title. Two or more voices without a name are one chip. */
  protected readonly chips = computed(() => {
    const all = this.speakers();
    const unknown = all.filter((s) => isUnknown(s));
    const chips = all.filter((s) => !isUnknown(s)).map((s) => ({ text: s, title: '', unknown: false }));
    if (unknown.length === 1) chips.push({ text: unknown[0], title: '', unknown: true });
    if (unknown.length > 1) chips.push({ text: `${unknown.length} unknown voices`, title: unknown.join(', '), unknown: true });
    return chips;
  });

  protected isMe(name: string): boolean {
    const me = this.myName().trim().toLowerCase();
    return !!me && name.toLowerCase() === me;
  }

  /** The transcript lines that contain the text to find. */
  protected readonly shownLines = computed(() => {
    const q = this.find().trim().toLowerCase();
    if (!q) return this.lines();
    return this.lines().filter((l) => `${l.speaker} ${l.text}`.toLowerCase().includes(q));
  });

  /** The line before this one has the same speaker: the name does not show again. */
  protected sameSpeaker(index: number): boolean {
    const lines = this.shownLines();
    return index > 0 && lines[index - 1].speaker === lines[index].speaker;
  }

  /** The due column shows only when a task has a date. */
  protected readonly hasDue = computed(() => !!this.detail()?.action_items.some((a) => a.due));

  protected plainTask(text: string): string {
    return plainLinks(text);
  }

  /** Tasks deleted on this page (`lm_id/ai_id`). They keep their row with **Undo** until the next load of the meeting. */
  protected readonly deletedTasks = signal<ReadonlySet<string>>(new Set());

  protected isDeleted(a: ActionItemInfo): boolean {
    return this.deletedTasks().has(`${a.lm_id}/${a.ai_id}`);
  }

  /** The tasks that are in the note now. */
  protected readonly actions = computed(() => this.detail()?.action_items.filter((a) => !this.isDeleted(a)) ?? []);

  protected readonly openActions = computed(() => this.actions().filter((a) => !a.done).length);

  protected readonly shownActions = computed(() => {
    const all = this.detail()?.action_items ?? [];
    return this.actionFilter() === 'open' ? all.filter((a) => !a.done) : all;
  });

  // ------------------------------------------------------- list width

  protected readonly listMin = 220;
  protected readonly listMax = 480;
  private readonly listEl = viewChild<ElementRef<HTMLElement>>('list');
  /** The width that the user chose, or null for the normal width. The CSS keeps room for the meeting. */
  protected readonly listWidth = signal(savedListWidth(this.listMin, this.listMax));
  /** The width on the screen, for the separator (WAI-ARIA window splitter). */
  protected readonly listNow = signal(this.listMin);

  protected startResize(event: PointerEvent): void {
    if (event.button !== 0) return;
    // No focus: WebKit then shows the focus line after the drag.
    event.preventDefault();
    const bar = event.currentTarget as HTMLElement;
    bar.setPointerCapture(event.pointerId);
  }

  protected resizeTo(event: PointerEvent): void {
    const bar = event.currentTarget as HTMLElement;
    const list = this.listEl()?.nativeElement;
    if (list && bar.hasPointerCapture(event.pointerId)) this.setListWidth(event.clientX - list.getBoundingClientRect().left);
  }

  /** Arrows change the width in steps of 16 px. Home and End give the limits. */
  protected onSplitKey(event: KeyboardEvent): void {
    const now = this.listEl()?.nativeElement.offsetWidth ?? this.listNow();
    const width =
      event.key === 'ArrowLeft' ? now - 16
      : event.key === 'ArrowRight' ? now + 16
      : event.key === 'Home' ? this.listMin
      : event.key === 'End' ? this.listMax
      : null;
    if (width === null) return;
    event.preventDefault();
    this.setListWidth(width);
    this.saveListWidth();
  }

  private setListWidth(width: number): void {
    this.listWidth.set(Math.round(Math.min(this.listMax, Math.max(this.listMin, width))));
  }

  protected saveListWidth(): void {
    try {
      const w = this.listWidth();
      if (w === null) localStorage.removeItem(LIST_KEY);
      else localStorage.setItem(LIST_KEY, String(w));
    } catch {
      /* the width stays for this page */
    }
  }

  protected resetListWidth(): void {
    this.listWidth.set(null);
    this.saveListWidth();
  }

  // ------------------------------------------------------- name speakers

  /** Known people, for the name suggestions. */
  protected readonly people = signal<PersonItem[]>([]);
  /** The typed name for each unknown speaker. */
  protected readonly draft = signal<Record<string, string>>({});
  protected readonly naming = signal<string | null>(null);
  protected readonly nameError = signal<string | null>(null);
  protected readonly named = signal<string | null>(null);
  /** The sample stops at this time (ms), or null. */
  private sampleEnd: number | null = null;
  protected readonly sampleOf = signal<string | null>(null);

  /** Unknown speakers of this meeting, each with its best sample line. */
  protected readonly unknown = computed(() =>
    this.speakers()
      .filter((s) => isUnknown(s))
      .map((name) => {
        const own = this.lines().filter((l) => l.speaker === name);
        // The line with the most text is the best sample of the voice (a long time can be silence).
        const best = own.reduce<TranscriptLine | null>((b, l) => (!b || l.text.length > b.text.length ? l : b), null);
        return { name, lines: own.length, sample: best };
      }),
  );

  protected setDraft(name: string, value: string): void {
    this.draft.update((d) => ({ ...d, [name]: value }));
  }

  /** Plays up to 8 s of the speaker's longest line. */
  protected playSample(name: string, line: TranscriptLine | null): void {
    if (!line) return;
    if (this.sampleOf() === name && this.playing()) {
      this.pause();
      return;
    }
    this.sampleOf.set(name);
    this.sampleEnd = Math.min(line.end_ms, line.start_ms + 8000);
    this.seek(line.start_ms, true);
  }

  /**
   * Gives the unknown speaker a name. A new name renames the person note
   * (the voiceprint stays with it). The name of a known person merges the
   * two, so the known person gets this voice too.
   */
  protected async saveName(name: string): Promise<void> {
    const typed = (this.draft()[name] ?? '').trim();
    if (!typed || this.naming()) return;
    this.naming.set(name);
    this.nameError.set(null);
    try {
      const people = await this.backend.listPeople();
      const from = people.find((p) => p.name === name);
      if (!from) throw new Error(`There is no person note for "${name}". Open the People page to check.`);
      const into = people.find((p) => p.name.toLowerCase() === typed.toLowerCase() && p.lm_person_id !== from.lm_person_id);
      if (into) await this.backend.mergePeople(from.lm_person_id, into.lm_person_id);
      else await this.backend.renamePerson(from.lm_person_id, typed);
      this.pause();
      this.draft.update((d) => {
        const next = { ...d };
        delete next[name];
        return next;
      });
      this.named.set(into ? `${name} is now ${into.name}. The app knows this voice from now on.` : `${name} is now ${typed}. The app knows this voice from now on.`);
      const id = this.id();
      if (id) await this.load(id, true);
      await this.dir.refresh();
    } catch (e) {
      this.nameError.set(e instanceof Error ? e.message : String(e));
    } finally {
      this.naming.set(null);
    }
  }

  // ------------------------------------------------------------- title

  protected readonly renaming = signal(false);
  protected readonly titleDraft = signal('');
  protected readonly titleBusy = signal(false);
  protected readonly titleError = signal<string | null>(null);
  private readonly titleEl = viewChild<ElementRef<HTMLInputElement>>('titleInput');
  private readonly renameBtnEl = viewChild<ElementRef<HTMLButtonElement>>('renameBtn');

  protected startRename(): void {
    this.titleDraft.set(this.detail()?.meeting.title ?? '');
    this.titleError.set(null);
    this.renaming.set(true);
    afterNextRender(() => this.titleEl()?.nativeElement.select(), { injector: this.injector });
  }

  protected cancelRename(): void {
    if (this.titleBusy()) return;
    this.renaming.set(false);
    afterNextRender(() => this.renameBtnEl()?.nativeElement.focus(), { injector: this.injector });
  }

  protected async saveTitle(): Promise<void> {
    const d = this.detail();
    const title = this.titleDraft().trim();
    if (!d || !title || this.titleBusy()) return;
    if (title === d.meeting.title) return this.cancelRename();
    this.titleBusy.set(true);
    this.titleError.set(null);
    try {
      const message = await this.backend.renameMeeting(d.meeting.lm_id, title);
      const detail = await this.backend.getMeeting(d.meeting.lm_id);
      if (this.id() === d.meeting.lm_id) {
        this.detail.set(detail);
        this.named.set(message);
      }
      await this.dir.refresh();
      this.titleBusy.set(false);
      this.cancelRename();
    } catch (e) {
      this.titleError.set(String(e));
    } finally {
      this.titleBusy.set(false);
    }
  }

  // ------------------------------------------------------------- action items

  private readonly tasks = inject(Tasks);
  private readonly injector = inject(Injector);
  protected readonly editing = signal<string | null>(null);
  protected readonly taskBusy = signal<string | null>(null);
  protected readonly taskError = signal<string | null>(null);

  private replaceTask(item: ActionItemInfo): void {
    this.detail.update((d) => d && { ...d, action_items: d.action_items.map((a) => (sameTask(a, item) ? item : a)) });
  }

  protected async toggleTask(a: ActionItemInfo, box: HTMLInputElement): Promise<void> {
    this.taskBusy.set(a.ai_id);
    this.taskError.set(null);
    try {
      this.replaceTask(await this.tasks.setDone(a, box.checked));
    } catch (e) {
      box.checked = a.done;
      this.taskError.set(String(e));
    } finally {
      this.taskBusy.set(null);
    }
  }

  protected removeTask(a: ActionItemInfo): Promise<void> {
    return this.setDeleted(a, true);
  }

  protected undoDelete(a: ActionItemInfo): Promise<void> {
    return this.setDeleted(a, false);
  }

  private async setDeleted(a: ActionItemInfo, gone: boolean): Promise<void> {
    const key = `${a.lm_id}/${a.ai_id}`;
    this.taskBusy.set(a.ai_id);
    this.taskError.set(null);
    try {
      await (gone ? this.tasks.delete(a) : this.tasks.restore(a));
      this.deletedTasks.update((s) => (gone ? new Set([...s, key]) : new Set([...s].filter((k) => k !== key))));
      afterNextRender(() => document.getElementById(`${gone ? 'undo' : 'delete'}-${a.ai_id}`)?.focus(), { injector: this.injector });
    } catch (e) {
      this.taskError.set(String(e));
    } finally {
      this.taskBusy.set(null);
    }
  }

  protected startEdit(a: ActionItemInfo): void {
    this.taskError.set(null);
    this.editing.set(a.ai_id);
  }

  /** Closes the form. The focus goes back to the Edit button. */
  protected stopEdit(a: ActionItemInfo): void {
    if (this.taskBusy()) return;
    this.editing.set(null);
    this.taskError.set(null);
    afterNextRender(() => document.getElementById(`edit-${a.ai_id}`)?.focus(), { injector: this.injector });
  }

  protected async saveTask(a: ActionItemInfo, draft: TaskDraft): Promise<void> {
    this.taskBusy.set(a.ai_id);
    this.taskError.set(null);
    try {
      this.replaceTask(await this.tasks.save(a, draft));
      this.taskBusy.set(null);
      this.stopEdit(a);
    } catch (e) {
      this.taskError.set(String(e));
    } finally {
      this.taskBusy.set(null);
    }
  }

  protected readonly hasAudio = computed(() => !!(this.detail()?.audio_others || this.detail()?.audio_me));
  protected readonly othersSrc = computed(() => this.fileUrl(this.detail()?.audio_others));
  /** The file of your track for the player. The app makes it at the first use, so it can come some seconds later. */
  private readonly voice = signal<string | null>(null);
  protected readonly meSrc = computed(() => this.fileUrl(this.voice()));

  protected readonly duration = computed(() => {
    const last = this.lines().at(-1);
    return Math.max(this.audioDuration(), last?.end_ms ?? 0, 1);
  });

  protected readonly activeBlock = computed(() => {
    const pos = this.shown();
    let active: string | null = null;
    for (const l of this.lines()) {
      if (l.start_ms <= pos) active = l.block_id;
      else break;
    }
    return this.playing() || pos > 0 ? active : null;
  });

  constructor() {
    if (this.backend.available) {
      void this.backend.getSettings().then((s) => this.myName.set(s.my_name));
      // The meeting on this page was processed (again): show the new text.
      const sub = this.backend.on('meeting_processed', (m) => {
        if (m.lm_id === this.id()) void this.load(m.lm_id);
      });
      inject(DestroyRef).onDestroy(() => void sub.then((off) => off()));
    }
    // Without a selected meeting: select the newest one.
    effect(() => {
      const first = this.dir.meetings()[0];
      if (!this.id() && first) {
        void this.router.navigate(['/meetings', first.lm_id], { replaceUrl: true });
      }
    });
    effect(() => {
      const id = this.id();
      untracked(() => {
        this.whoOpen.set(false);
        if (id) void this.load(id);
      });
    });
    // A time or a line in the address: go there once the transcript is loaded.
    effect(() => {
      const lines = this.lines();
      const block = this.block();
      const t = this.t();
      if (!lines.length || (!block && !t)) return;
      const ms = block ? lines.find((l) => l.block_id === block)?.start_ms : Number(t);
      if (ms !== undefined && Number.isFinite(ms)) {
        untracked(() => {
          this.tab.set('transcript');
          this.seek(ms, true);
        });
      }
    });
    // A link that asks for the names: show the card, also when it was closed. The request
    // leaves the address at once, so a later change on the page does not show the card again.
    effect(() => {
      if (!this.names()) return;
      untracked(() => {
        this.tab.set('summary');
        this.whoHidden.set(false);
        this.whoOpen.set(true);
        void this.router.navigate([], { queryParams: {}, replaceUrl: true });
      });
    });
    // The width of the list on the screen, for the separator.
    const size = new ResizeObserver(([e]) => this.listNow.set(Math.round((e.target as HTMLElement).offsetWidth)));
    afterNextRender(() => this.listEl() && size.observe(this.listEl()!.nativeElement));
    inject(DestroyRef).onDestroy(() => size.disconnect());
    // Keep the line that plays in view.
    effect(() => {
      const b = this.activeBlock();
      if (!b || !this.following()) return;
      queueMicrotask(() =>
        this.transcriptEl()?.nativeElement.querySelector(`#line-${b}`)?.scrollIntoView({
          block: 'nearest',
          behavior: this.scrub() === null ? 'smooth' : 'auto',
        }),
      );
    });
  }

  private fileUrl(path: string | null | undefined): string | null {
    return path && this.backend.available ? this.backend.fileUrl(path) : null;
  }

  private async load(id: string, keepMessage = false): Promise<void> {
    this.pause();
    this.confirmDelete.set(false);
    this.whoHidden.set(false);
    this.find.set('');
    this.reprocessed.set(false);
    this.nameError.set(null);
    this.renaming.set(false);
    this.editing.set(null);
    this.taskError.set(null);
    if (!keepMessage) this.named.set(null);
    this.position.set(0);
    this.scrub.set(null);
    this.voice.set(null);
    this.audioDuration.set(0);
    this.following.set(false);
    this.loadError.set(null);
    try {
      const [detail, lines, people] = await Promise.all([
        this.backend.getMeeting(id),
        this.backend.getTranscript(id),
        this.backend.listPeople().catch(() => [] as PersonItem[]),
      ]);
      if (id !== this.id()) return;
      this.detail.set(detail);
      this.lines.set(lines);
      if (detail.audio_me) {
        void this.backend
          .getVoiceAudio(id)
          .catch(() => detail.audio_me)
          .then((path) => id === this.id() && this.voice.set(path));
      }
      this.people.set(people.filter((p) => !isUnknown(p.name)));
    } catch (e) {
      this.detail.set(null);
      this.lines.set([]);
      this.loadError.set(String(e));
    }
  }

  protected select(m: MeetingItem): void {
    void this.router.navigate(['/meetings', m.lm_id]);
  }

  // ------------------------------------------------------------- player

  private tracks(): HTMLAudioElement[] {
    return [this.othersEl()?.nativeElement, this.meEl()?.nativeElement].filter((a): a is HTMLAudioElement => !!a);
  }

  /** The track that sets the time: the other voices, else your voice. */
  private master(): HTMLAudioElement | undefined {
    return this.tracks()[0];
  }

  protected toggle(): void {
    if (this.playing()) this.pause();
    else this.play();
  }

  /** A play request that waits until the audio files are ready. */
  private wantPlay = false;

  protected play(): void {
    const tracks = this.tracks();
    if (!tracks.length || tracks.some((a) => a.readyState < HTMLMediaElement.HAVE_METADATA)) {
      this.wantPlay = true;
      return;
    }
    this.wantPlay = false;
    // At the end, Play starts again from the start.
    if (this.master()?.ended || this.position() >= this.duration() - 100) this.position.set(0);
    const at = this.position() / 1000;
    for (const a of tracks) {
      a.currentTime = at;
      a.playbackRate = this.sampleEnd !== null ? 1 : this.speed();
    }
    this.following.set(true);
    Promise.all(tracks.map((a) => a.play()))
      .then(() => this.playing.set(true))
      .catch(() => this.pause());
  }

  protected pause(): void {
    this.wantPlay = false;
    this.sampleEnd = null;
    this.sampleOf.set(null);
    for (const a of this.tracks()) a.pause();
    this.playing.set(false);
  }

  protected seek(ms: number, play = false): void {
    this.position.set(Math.max(0, ms));
    for (const a of this.tracks()) a.currentTime = ms / 1000;
    this.following.set(true);
    if (play) this.play();
  }

  /** A jump by the user. It also ends a voice sample, so that the audio does not stop at the end of the sample. */
  private jump(ms: number): void {
    this.sampleEnd = null;
    this.sampleOf.set(null);
    this.seek(Math.min(this.duration(), Math.max(0, ms)), this.playing());
  }

  private timeAt(event: PointerEvent): number {
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * this.duration();
  }

  protected scrubStart(event: PointerEvent): void {
    if (event.button !== 0) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    this.following.set(true);
    this.scrub.set(this.timeAt(event));
  }

  protected scrubMove(event: PointerEvent): void {
    const t = this.timeAt(event);
    this.hover.set(t);
    if (this.scrub() !== null) this.scrub.set(t);
  }

  protected scrubEnd(): void {
    const t = this.scrub();
    if (t === null) return;
    this.jump(t);
    this.scrub.set(null);
  }

  /** Arrows: 5 s. Page Up and Page Down: 30 s. Home and End: the limits. Escape stops a drag. */
  protected onBarKey(event: KeyboardEvent): void {
    const at = this.position();
    const to: Record<string, number> = {
      ArrowLeft: at - 5000,
      ArrowDown: at - 5000,
      ArrowRight: at + 5000,
      ArrowUp: at + 5000,
      PageDown: at - 30000,
      PageUp: at + 30000,
      Home: 0,
      End: this.duration(),
    };
    if (event.key === 'Escape' && this.scrub() !== null) this.scrub.set(null);
    else if (event.key === ' ') this.toggle();
    else if (event.key in to) this.jump(to[event.key]);
    else return;
    event.preventDefault();
  }

  protected onTimeUpdate(): void {
    const m = this.master();
    if (!m) return;
    this.position.set(m.currentTime * 1000);
    if (this.sampleEnd !== null && m.currentTime * 1000 >= this.sampleEnd) this.pause();
    // Keep the second track in step with the first one.
    for (const a of this.tracks().slice(1)) {
      if (Math.abs(a.currentTime - m.currentTime) > 0.25) a.currentTime = m.currentTime;
      // Your track can be ready after the start: it joins here.
      if (this.playing() && a.paused && !a.ended && a.readyState >= HTMLMediaElement.HAVE_METADATA) {
        a.playbackRate = m.playbackRate;
        a.play().catch(() => undefined);
      }
    }
  }

  protected onMeta(): void {
    const d = Math.max(...this.tracks().map((a) => (Number.isFinite(a.duration) ? a.duration : 0)));
    this.audioDuration.set(d * 1000);
    if (this.playing()) return;
    const tracks = this.tracks();
    if (tracks.every((a) => a.readyState >= HTMLMediaElement.HAVE_METADATA)) {
      for (const a of tracks) a.currentTime = this.position() / 1000;
      if (this.wantPlay) this.play();
    }
  }

  protected onEnded(): void {
    this.playing.set(false);
  }

  /** 1× → 1.25× → 1.5× → 2× → 1×. */
  protected nextSpeed(): void {
    const steps = [1, 1.25, 1.5, 2];
    const next = steps[(steps.indexOf(this.speed()) + 1) % steps.length];
    this.speed.set(next);
    for (const a of this.tracks()) a.playbackRate = next;
  }

  protected skip(deltaMs: number): void {
    this.jump(this.position() + deltaMs);
  }

  // ------------------------------------------------------------- actions

  protected open(uri: string | null | undefined): void {
    if (uri) void this.backend.openObsidianLink(uri);
  }

  protected reprocessed = signal(false);

  /** Which text was copied last ('summary' | 'transcript'), for 2 s. */
  protected readonly copied = signal<'summary' | 'transcript' | null>(null);
  private copiedTimer: ReturnType<typeof setTimeout> | undefined;

  protected async copy(what: 'summary' | 'transcript'): Promise<void> {
    const d = this.detail();
    if (!d) return;
    const text = what === 'summary' ? summaryText(d.meeting, d.summary ?? '', this.actions()) : transcriptText(d.meeting, this.lines());
    try {
      await copyText(text);
      this.copied.set(what);
      clearTimeout(this.copiedTimer);
      this.copiedTimer = setTimeout(() => this.copied.set(null), 2000);
    } catch (e) {
      this.loadError.set(e instanceof Error ? e.message : String(e));
    }
  }
  protected readonly confirmDelete = signal(false);

  /** Opens the delete confirm step. Focus starts on "Cancel". */
  protected askDelete(): void {
    this.confirmDelete.set(true);
    setTimeout(() => this.cancelDeleteEl()?.nativeElement.focus());
  }

  /** Closes the delete confirm step. Focus goes back to "Delete meeting". */
  protected cancelDelete(): void {
    if (this.deleting()) return;
    this.confirmDelete.set(false);
    setTimeout(() => this.deleteBtnEl()?.nativeElement.focus());
  }
  protected readonly deleting = signal(false);
  /** The message after a delete, shown in the list column. */
  protected readonly deleted = signal<string | null>(null);

  protected async deleteMeeting(): Promise<void> {
    const d = this.detail();
    if (!d) return;
    this.deleting.set(true);
    try {
      const msg = await this.backend.deleteMeeting(d.meeting.lm_id);
      this.pause();
      this.detail.set(null);
      this.lines.set([]);
      this.confirmDelete.set(false);
      this.deleted.set(msg);
      await this.dir.refresh();
      const next = this.dir.meetings()[0];
      void this.router.navigate(next ? ['/meetings', next.lm_id] : ['/meetings'], { replaceUrl: true });
    } catch (e) {
      this.loadError.set(String(e));
    } finally {
      this.deleting.set(false);
    }
  }

  protected async reprocess(): Promise<void> {
    const d = this.detail();
    if (!d) return;
    try {
      await this.backend.reprocessMeeting(d.meeting.lm_id);
      this.reprocessed.set(true);
    } catch (e) {
      this.loadError.set(String(e));
    }
  }

  protected metaText(m: MeetingItem): string {
    const parts: string[] = [];
    if (m.duration_min !== null) parts.push(`${m.duration_min} min`);
    if (m.speakers.length) parts.push(`${m.speakers.length} ${m.speakers.length === 1 ? 'voice' : 'voices'}`);
    return parts.join(', ');
  }

  /** "Tue, 2 Mar 2027", "10:00 – 11:00", "60 min". */
  protected headMeta(m: MeetingItem): { date: string; time: string | null; length: string | null } {
    let time: string | null = m.start;
    if (m.start && m.duration_min !== null) {
      const [h, min] = m.start.split(':').map(Number);
      if (Number.isFinite(h) && Number.isFinite(min)) {
        const end = (h * 60 + min + m.duration_min) % (24 * 60);
        time = `${m.start} – ${String(Math.floor(end / 60)).padStart(2, '0')}:${String(end % 60).padStart(2, '0')}`;
      }
    }
    return { date: dayLabel(m.date), time, length: m.duration_min !== null ? `${m.duration_min} min` : null };
  }

  protected headDate(m: MeetingItem): string {
    let s = dayLabel(m.date);
    if (m.start) s += `, ${m.start}`;
    if (m.duration_min !== null) s += ` (${m.duration_min} min)`;
    return s;
  }

  /** The status pill of a meeting in the list. The normal status (processed) has no pill. */
  protected pill(m: MeetingItem): { text: string; kind: string } | null {
    switch (m.status) {
      case 'processed':
        return null;
      case 'summary_pending':
        return { text: 'Summary pending', kind: 'pending' };
      case 'failed':
        return { text: 'Failed', kind: 'pending' };
      case 'recording':
        return { text: 'Recording', kind: 'recording' };
      case 'processing':
        return { text: 'Processing', kind: 'processing' };
      default:
        return { text: m.status.replace(/_/g, ' '), kind: '' };
    }
  }

  protected statusText(status: string): string | null {
    switch (status) {
      case 'processed':
        return null;
      case 'summary_pending':
        return 'Summary pending';
      case 'failed':
        return 'Failed';
      default:
        return status.replace(/_/g, ' ');
    }
  }
}
