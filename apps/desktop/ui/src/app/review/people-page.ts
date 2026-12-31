import { NgTemplateOutlet } from '@angular/common';
import { Component, DestroyRef, computed, inject, input, signal } from '@angular/core';

import { Backend } from '../core/backend';
import type { PersonItem } from '../core/generated/types';
import { isUnknown } from './speakers';

/** People and their voiceprints: rename unknown speakers, join duplicates. */
@Component({
  selector: 'lm-people-page',
  template: `
    <header class="ui-top" data-tauri-drag-region="deep">
      <h1>People</h1>
      <p>Name a voice one time. The app then uses this name in the next meetings.</p>
    </header>
    <div class="ui-page">
      @if (problem(); as p) {<p class="ui-problem" role="alert">{{ p }}</p>}
      @if (done(); as d) {<p class="ok" role="status">{{ d }}</p>}

      @if (unknown().length) {
        <h2 class="group">Name these voices</h2>
        <ul class="people">
          @for (p of unknown(); track p.lm_person_id) {
            <ng-container *ngTemplateOutlet="row; context: { $implicit: p }" />
          }
        </ul>
      }
      <h2 class="group">Known people</h2>
      <ul class="people">
        @for (p of known(); track p.lm_person_id) {
          <ng-container *ngTemplateOutlet="row; context: { $implicit: p }" />
        } @empty {
          <li class="ui-muted">No people yet.</li>
        }
      </ul>
    </div>

    <ng-template #row let-p>
      <li [class.is-focus]="p.name === name()">
        @if (p.sample; as s) {
          <button type="button" class="play" (click)="play(p)"
            [attr.aria-label]="(playing() === p.lm_person_id ? 'Stop the voice sample of ' : 'Play a voice sample of ') + p.name">
            <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
              @if (playing() === p.lm_person_id) {<rect x="3.5" y="3" width="3" height="10" rx="0.6" /><rect x="9.5" y="3" width="3" height="10" rx="0.6" />}
              @else {<path d="M4.5 2.8v10.4L13 8z" />}
            </svg>
          </button>
        }
        <div class="who">
          <span class="meta">
            <span class="name">{{ p.name }}@if (p.is_me) {<span class="me">You</span>}</span>
            <span>{{ p.meetings }} {{ p.meetings === 1 ? 'meeting' : 'meetings' }}</span>
          </span>
          @if (p.sample; as s) {
            <span class="quote" [title]="s.text">“{{ s.text }}”</span>
          }
          <span class="source" [title]="p.sample?.meeting_title ?? ''">
            <span class="voice" [class.has]="p.is_me || p.samples > 0">{{ voice(p) }}</span>
            @if (p.sample; as s) {<span>{{ s.date }}, {{ s.meeting_title }}</span>}
          </span>
        </div>
        @if (editing() === p.lm_person_id) {
          @if (mode() === 'rename') {
            <form class="edit" (submit)="$event.preventDefault(); rename(p)">
              <input class="ui-input" [value]="draft()" (input)="draft.set($any($event.target).value)" aria-label="New name" placeholder="Real name" autofocus />
              <button class="ui-btn ui-btn--main" type="submit" [disabled]="busy() || !draft().trim()">Save name</button>
              <button class="ui-btn ui-btn--quiet" type="button" (click)="editing.set(null)">Cancel</button>
            </form>
          } @else {
            <form class="edit" (submit)="$event.preventDefault(); merge(p)">
              <select class="ui-input" [value]="target()" (change)="target.set($any($event.target).value)" aria-label="Same person as">
                <option value="">Same person as…</option>
                @for (o of others(p); track o.lm_person_id) {<option [value]="o.lm_person_id">{{ o.name }}</option>}
              </select>
              <button class="ui-btn ui-btn--main" type="submit" [disabled]="busy() || !target()">Merge</button>
              <button class="ui-btn ui-btn--quiet" type="button" (click)="editing.set(null)">Cancel</button>
            </form>
          }
        } @else {
          <div class="actions">
            <button type="button" class="ui-btn" (click)="startRename(p)">{{ isUnknown(p.name) ? 'Give a name' : 'Rename' }}</button>
            @if (!p.is_me) {<button type="button" class="ui-btn ui-btn--quiet" (click)="startMerge(p)">Merge…</button>}
            <button type="button" class="ui-btn ui-btn--quiet" (click)="openNote(p)" [disabled]="!p.obsidian_uri">Open note</button>
          </div>
        }
      </li>
    </ng-template>
  `,
  styles: `
    .group { margin: 0 0 8px; font: var(--lm-text-heading); }
    .people { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 560px), 1fr)); gap: 8px; }
    .people + .group { margin-top: 18px; }
    .people li { display: flex; flex-wrap: wrap; gap: 8px 12px; align-items: center; justify-content: space-between; min-width: 0;
      padding: 8px 12px; border: 1px solid var(--lm-border); border-radius: var(--lm-radius-md); background: var(--lm-raised); }
    .people li.is-focus { box-shadow: 0 0 0 2px var(--lm-bg), 0 0 0 4px var(--lm-accent); }
    .who { display: grid; gap: 1px; flex: 1 1 200px; min-width: 0; }
    .play { flex: none; display: grid; place-items: center; width: 32px; height: 32px; border: 1px solid var(--lm-border-strong); border-radius: 50%;
      background: var(--lm-bg); color: var(--lm-text); cursor: pointer; }
    .play:hover { background: var(--lm-border); }
    .quote { overflow: hidden; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; font: var(--lm-text-small); color: var(--lm-text); }
    .source { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font: var(--lm-text-small); color: var(--lm-text-2); }
    .name { font: var(--lm-text-heading); color: var(--lm-text); }
    .me { margin-left: 8px; padding: 0 7px; border-radius: var(--lm-radius-pill); background: var(--lm-accent-soft); color: var(--lm-accent-text); font: var(--lm-text-label); font-weight: 600; }
    .meta { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 12px; font: var(--lm-text-small); color: var(--lm-text-2); }
    .voice { margin-right: 10px; }
    .voice::before { content: ''; display: inline-block; width: 7px; height: 7px; margin-right: 6px; border-radius: 50%; background: var(--lm-warn-text); }
    .voice.has::before { background: var(--lm-ok); }
    .actions, .edit { display: flex; gap: 4px; align-items: center; }
    .actions .ui-btn { padding-inline: 10px; }
    .edit .ui-input { width: 200px; }
    .ok { color: var(--lm-ok); font-weight: 600; }
  `,
  imports: [NgTemplateOutlet],
})
export class PeoplePage {
  private readonly backend = inject(Backend);

  /** `?name=` from a link in a summary: shows that person. */
  readonly name = input<string>();

  protected readonly people = signal<PersonItem[]>([]);
  protected readonly editing = signal<string | null>(null);
  protected readonly mode = signal<'rename' | 'merge'>('rename');
  protected readonly draft = signal('');
  protected readonly target = signal('');
  protected readonly busy = signal(false);
  protected readonly problem = signal<string | null>(null);
  protected readonly done = signal<string | null>(null);

  protected readonly unknown = computed(() => this.people().filter((p) => isUnknown(p.name)));
  protected readonly known = computed(() => this.people().filter((p) => !isUnknown(p.name)));

  protected readonly isUnknown = isUnknown;

  /** What the app has to know this person again. Your own voice comes from the microphone track. */
  protected voice(p: PersonItem): string {
    if (p.is_me) return 'Your microphone';
    if (!p.samples) return 'Voice not saved: too little speech';
    return `Voice saved (${p.samples} ${p.samples === 1 ? 'sample' : 'samples'})`;
  }

  /** The person whose voice sample plays now. */
  protected readonly playing = signal<string | null>(null);
  private readonly audio = new Audio();

  /** Plays up to 8 s of the person's voice from a meeting. */
  protected async play(p: PersonItem): Promise<void> {
    const same = this.playing() === p.lm_person_id;
    this.stop();
    const s = p.sample;
    if (same || !s) return;
    this.playing.set(p.lm_person_id);
    this.problem.set(null);
    try {
      const m = await this.backend.getMeeting(s.lm_id);
      const mine = p.is_me && m.audio_me ? await this.backend.getVoiceAudio(s.lm_id).catch(() => m.audio_me) : m.audio_me;
      const path = p.is_me ? (mine ?? m.audio_others) : (m.audio_others ?? mine);
      if (!path) throw new Error('The audio of this meeting is not on this Mac.');
      if (this.playing() !== p.lm_person_id) return;
      const end = Math.min(s.end_ms, s.start_ms + 8000) / 1000;
      this.audio.src = this.backend.fileUrl(path);
      this.audio.onloadedmetadata = () => (this.audio.currentTime = s.start_ms / 1000);
      this.audio.ontimeupdate = () => {
        if (this.audio.currentTime >= end) this.stop();
      };
      this.audio.onended = () => this.stop();
      await this.audio.play();
    } catch (e) {
      // A second click stops the sample before it starts: this is not an error.
      if (this.playing() !== p.lm_person_id) return;
      this.stop();
      this.problem.set(e instanceof Error ? e.message : String(e));
    }
  }

  private stop(): void {
    this.playing.set(null);
    this.audio.pause();
  }

  constructor() {
    void this.load();
    inject(DestroyRef).onDestroy(() => this.stop());
    if (this.backend.available) void this.backend.on('vault_changed', () => void this.load());
  }

  private async load(): Promise<void> {
    if (!this.backend.available) return;
    try {
      this.people.set(await this.backend.listPeople());
    } catch (e) {
      this.problem.set(String(e));
    }
  }

  protected others(p: PersonItem): PersonItem[] {
    return this.people().filter((o) => o.lm_person_id !== p.lm_person_id);
  }

  protected startRename(p: PersonItem): void {
    this.mode.set('rename');
    this.draft.set(isUnknown(p.name) ? '' : p.name);
    this.editing.set(p.lm_person_id);
  }

  protected startMerge(p: PersonItem): void {
    this.mode.set('merge');
    this.target.set('');
    this.editing.set(p.lm_person_id);
  }

  private async act(f: () => Promise<void>, ok: string): Promise<void> {
    this.busy.set(true);
    this.problem.set(null);
    this.done.set(null);
    try {
      await f();
      this.editing.set(null);
      this.done.set(ok);
      await this.load();
    } catch (e) {
      this.problem.set(String(e));
    } finally {
      this.busy.set(false);
    }
  }

  protected rename(p: PersonItem): Promise<void> {
    const name = this.draft().trim();
    return this.act(() => this.backend.renamePerson(p.lm_person_id, name), `${p.name} is now ${name}.`);
  }

  protected merge(p: PersonItem): Promise<void> {
    const into = this.people().find((o) => o.lm_person_id === this.target());
    return this.act(() => this.backend.mergePeople(p.lm_person_id, this.target()), `${p.name} is now part of ${into?.name ?? 'the other person'}.`);
  }

  protected openNote(p: PersonItem): void {
    if (p.obsidian_uri) void this.backend.openObsidianLink(p.obsidian_uri);
  }
}
