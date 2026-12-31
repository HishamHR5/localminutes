import { Component, computed, DestroyRef, inject, input, signal } from '@angular/core';
import { form, FormField, max, min } from '@angular/forms/signals';

import { Backend } from '../core/backend';
import { Directory } from '../core/directory';
import { Router } from '@angular/router';

import { modelTitle } from '../core/model-names';
import type { AppStatus, AsrModel, Settings } from '../core/generated/types';
import { type ThemeChoice, setThemeChoice, themeChoice } from '../core/theme';

/**
 * Form model. HTML inputs cannot hold `null`, so the two optional settings
 * use plain values here: an empty vault path and `0` days mean "not set".
 */
type SettingsForm = Omit<Settings, 'vault_path' | 'audio_retention_days'> & {
  vault_path: string;
  audio_retention_days: number;
};

function toForm(s: Settings): SettingsForm {
  return { ...s, vault_path: s.vault_path ?? '', audio_retention_days: s.audio_retention_days ?? 0 };
}

function fromForm(f: SettingsForm): Settings {
  return {
    ...f,
    vault_path: f.vault_path.trim() === '' ? null : f.vault_path.trim(),
    audio_retention_days: f.audio_retention_days > 0 ? f.audio_retention_days : null,
  };
}

/** Names of the speech models (the full list is on the Models page). */
const SPEECH_NAMES: Record<AsrModel, string> = {
  'parakeet-tdt-v3': 'Parakeet TDT v3',
  'parakeet-tdt-v2': 'Parakeet TDT v2',
  'whisper-large-v3-turbo': 'Whisper large-v3 turbo',
  'sense-voice': 'SenseVoice',
  'moonshine-base-en': 'Moonshine base',
};

/** `00:12:45` from seconds. */
function clock(total: number): string {
  const s = Math.max(0, Math.floor(total));
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(Math.floor(s / 3600))}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}`;
}

/** One line of the setup check list in the display panel. */
interface ReadyItem {
  label: string;
  ok: boolean;
  detail: string;
}

/** Pipeline step ids (Rust `Step`) as words for the user. */
const STEP_TEXT: Record<string, string> = {
  transcribe: 'Turning speech into text',
  diarize: 'Separating the voices',
  speakers: 'Matching voices to people',
  summary: 'Writing the summary',
  notes: 'Writing the notes into the vault',
  index: 'Updating the search index',
  done: 'Done',
  waiting: 'Waits until the recording stops',
};

function stepText(step: string): string {
  return STEP_TEXT[step] ?? step;
}

type Section = 'appearance' | 'you' | 'recording' | 'speech' | 'processing' | 'audio' | 'index';

type Mode = 'idle' | 'consent' | 'recording' | 'processing' | 'error';

@Component({
  selector: 'lm-settings-page',
  imports: [FormField],
  // Standalone window: this page is the main landmark. Embedded: the review shell has <main>.
  host: { '[class.embedded]': 'embedded()', '[attr.role]': "embedded() ? null : 'main'" },
  templateUrl: './settings-page.html',
  styleUrl: './settings-page.css',
})
export class SettingsPage {
  private readonly backend = inject(Backend);
  private readonly dir = inject(Directory);
  private readonly router = inject(Router);

  /** True in the Settings tab of the main window (route data): the main
   * window shows the recorder already, so the page hides its own. */
  readonly embedded = input(false);

  protected readonly obsidian = computed(() => this.model().notes_app === 'obsidian');

  /** Makes ~/Documents/LocalMinutes Notes and puts its path in the form. */
  protected async makeFolder(): Promise<void> {
    try {
      const path = await this.backend.createNotesFolder();
      this.f.vault_path().value.set(path);
      this.message.set({ kind: 'ok', text: `The folder ${path} is ready. Click Save to use it.` });
    } catch (e) {
      this.message.set({ kind: 'error', text: String(e) });
    }
  }

  protected readonly sections: { id: Section; label: string }[] = [
    { id: 'appearance', label: 'Appearance' },
    { id: 'you', label: 'You and your notes' },
    { id: 'recording', label: 'Recording' },
    { id: 'speech', label: 'Speech and summary' },
    { id: 'processing', label: 'Processing' },
    { id: 'audio', label: 'Audio files' },
    { id: 'index', label: 'Search index' },
  ];

  /** The page shows one group at a time. The form keeps the changes of all groups. */
  protected readonly section = signal<Section>('appearance');

  /** The theme and the index need no Save: the buttons show there only with a change or a message. */
  protected readonly showSave = computed(
    () => this.dirty() || !!this.message() || !['appearance', 'index'].includes(this.section()),
  );

  protected readonly modelTitle = modelTitle;

  protected readonly theme = themeChoice;
  protected readonly themes: { value: ThemeChoice; label: string; help: string }[] = [
    { value: 'system', label: 'System', help: 'Follows the macOS setting.' },
    { value: 'light', label: 'Light', help: 'Light colors at all times.' },
    { value: 'dark', label: 'Dark', help: 'Dark colors at all times.' },
  ];

  protected chooseTheme(choice: ThemeChoice): void {
    setThemeChoice(choice);
  }

  protected readonly status = signal<AppStatus | null>(null);
  protected readonly loaded = signal(false);
  protected readonly saving = signal(false);
  protected readonly message = signal<{ kind: 'ok' | 'error'; text: string } | null>(null);

  private readonly model = signal<SettingsForm>({
    my_name: '',
    vault_path: '',
    meetings_folder: 'Meetings',
    people_folder: 'People',
    audio_location: 'outside',
    note_name_template: '{date} {title}',
    tasks_format: 'obsidian-tasks',
    auto_record: true,
    ask_before_recording: true,
    stop_timeout_secs: 60,
    detect_browser_meetings: true,
    detect_zoom: true,
    detect_whatsapp: true,
    asr_model: 'parakeet-tdt-v3',
    language: 'auto',
    llm_model: '',
    embedding_model: 'nomic-embed-text',
    speaker_similarity_threshold: 0.7,
    compress_audio: true,
    audio_retention_days: 0,
    models_dir: '',
    notes_app: 'obsidian',
    process_when: 'when-not-recording',
    processing_speed: 'normal',
  });
  /** The settings as saved: the save bar compares the form with them. */
  private readonly saved = signal<string>('');
  protected readonly dirty = computed(() => this.loaded() && JSON.stringify(this.model()) !== this.saved());

  /** Same limits as `Settings::validate` in Rust. Rust stays the final check. */
  protected readonly f = form(this.model, (p) => {
    min(p.stop_timeout_secs, 10);
    max(p.stop_timeout_secs, 3600);
    min(p.speaker_similarity_threshold, 0);
    max(p.speaker_similarity_threshold, 1);
    min(p.audio_retention_days, 0);
  });

  /** The model choice is on the Models page. This page only shows it. */
  protected readonly speechName = computed(() => SPEECH_NAMES[this.model().asr_model] ?? this.model().asr_model);
  protected readonly speechMissing = computed(() => (this.status()?.missing_models.length ?? 0) > 0);

  protected readonly indexMessage = signal<string | null>(null);
  protected readonly indexBusy = signal(false);
  protected readonly actionMessage = signal<{ kind: 'ok' | 'error'; text: string } | null>(null);
  protected readonly busy = signal(false);

  /** Updated every second while a recording runs (the timer). */
  private readonly now = signal(Date.now());

  protected readonly mode = computed<Mode>(() => {
    switch (this.status()?.recording.state) {
      case 'recording':
        return 'recording';
      case 'waiting_for_consent':
        return 'consent';
      case 'processing':
        return 'processing';
      case 'error':
        return 'error';
      default:
        return 'idle';
    }
  });

  /** The time shows only while the app records or processes. */
  protected readonly display = computed<{ word: string; line: string; time: string | null }>(() => {
    const r = this.status()?.recording;
    switch (r?.state) {
      case 'recording':
        return { word: 'Recording', line: r.title, time: clock((this.now() - Date.parse(r.started_at)) / 1000) };
      case 'waiting_for_consent':
        return { word: 'Meeting detected', line: 'Answer in the small window: Record or Skip.', time: null };
      case 'processing':
        return { word: 'Processing', line: `${stepText(r.step)}…`, time: `${r.percent}%` };
      case 'error':
        return { word: 'Problem', line: r.message, time: null };
      default: {
        const auto = this.model().auto_record;
        if (this.status()?.needs_setup) {
          return { word: 'Setup', line: 'Set your name and the vault folder below, then save.', time: null };
        }
        return {
          word: 'Ready',
          line: auto ? 'The app starts when a meeting uses the microphone.' : 'Automatic detection is off. Start a recording by hand.',
          time: null,
        };
      }
    }
  });

  protected readonly ready = computed<ReadyItem[]>(() => {
    const s = this.status();
    const m = this.model();
    return [
      {
        label: 'Vault',
        ok: !!s && !s.needs_setup,
        detail: s && !s.needs_setup ? m.vault_path : 'Set your name and the vault folder.',
      },
      {
        label: 'Speech model',
        ok: !!s && s.missing_models.length === 0,
        detail:
          s && s.missing_models.length > 0
            ? 'Not installed. The app records, but makes no transcripts. Open Models.'
            : `${this.speechName()}. Works offline.`,
      },
      {
        label: 'Summary model',
        ok: !!s && !s.summary_problem,
        detail: s?.summary_problem ?? modelTitle(m.llm_model),
      },
    ];
  });

  constructor() {
    void this.load();
    if (!this.backend.available) {
      return;
    }
    const timer = setInterval(() => {
      if (this.mode() === 'recording') {
        this.now.set(Date.now());
      }
    }, 1000);
    const refresh = () => void this.refreshStatus();
    const subs = [
      this.backend.on('recording_state_changed', refresh),
      this.backend.on('pipeline_progress', refresh),
      this.backend.on('meeting_processed', refresh),
      this.backend.on('error', refresh),
      this.backend.on('models_changed', () => void this.syncModels()),
    ];
    inject(DestroyRef).onDestroy(() => {
      clearInterval(timer);
      subs.forEach((u) => void u.then((f) => f()));
    });
  }

  private async load(): Promise<void> {
    if (!this.backend.available) {
      this.message.set({ kind: 'error', text: 'Open this window from the LocalMinutes menu-bar icon (Settings…).' });
      return;
    }
    try {
      const [status, settings] = await Promise.all([this.backend.getStatus(), this.backend.getSettings()]);
      this.status.set(status);
      this.setModel(settings);
      // The first start: go to the name and the folder.
      if (status.needs_setup) this.section.set('you');
      this.loaded.set(true);
    } catch (e) {
      this.message.set({ kind: 'error', text: String(e) });
    }
  }

  private setModel(s: Settings): void {
    const f = toForm(s);
    this.model.set(f);
    this.saved.set(JSON.stringify(f));
  }

  private async refreshStatus(): Promise<void> {
    try {
      this.status.set(await this.backend.getStatus());
      this.now.set(Date.now());
    } catch {
      // The next event tries again.
    }
  }

  protected stepText(step: string): string {
    return stepText(step);
  }

  /** A change on the Models page: show the new choice, keep the other edits in the form. */
  private async syncModels(): Promise<void> {
    try {
      const [status, s] = await Promise.all([this.backend.getStatus(), this.backend.getSettings()]);
      this.status.set(status);
      const pick = { asr_model: s.asr_model, llm_model: s.llm_model };
      this.model.update((m) => ({ ...m, ...pick }));
      this.saved.update((json) => JSON.stringify({ ...JSON.parse(json), ...pick }));
    } catch {
      // The next event tries again.
    }
  }

  /** The Models page of the main window. */
  protected openModels(): void {
    if (this.embedded()) void this.router.navigate(['/models']);
    else void this.backend.openModelsPage();
  }

  protected async rebuildIndex(): Promise<void> {
    this.indexBusy.set(true);
    this.indexMessage.set(null);
    try {
      const r = await this.backend.rebuildIndex();
      this.indexMessage.set(`Index rebuilt: ${r.meetings} meetings, ${r.people} people.`);
    } catch (e) {
      this.indexMessage.set(String(e));
    } finally {
      this.indexBusy.set(false);
    }
  }

  /** Runs one recorder action and shows its result. */
  protected async act(action: 'start' | 'stop' | 'open' | 'reprocess'): Promise<void> {
    this.busy.set(true);
    this.actionMessage.set(null);
    try {
      if (action === 'start') {
        await this.backend.startRecording();
      } else if (action === 'stop') {
        await this.backend.stopRecording();
      } else if (action === 'open') {
        await this.backend.openInObsidian();
      } else {
        await this.backend.reprocessMeeting();
        this.actionMessage.set({ kind: 'ok', text: 'Re-process started. The menu-bar icon shows the progress.' });
      }
      await this.refreshStatus();
    } catch (e) {
      this.actionMessage.set({ kind: 'error', text: String(e) });
    } finally {
      this.busy.set(false);
    }
  }

  protected async save(event: Event): Promise<void> {
    event.preventDefault();
    if (this.f().invalid()) {
      // Show the group with the wrong value.
      if (this.f.stop_timeout_secs().invalid()) this.section.set('recording');
      else if (this.f.speaker_similarity_threshold().invalid()) this.section.set('speech');
      else if (this.f.audio_retention_days().invalid()) this.section.set('audio');
      this.message.set({ kind: 'error', text: 'Some values are out of range. Correct the marked field.' });
      return;
    }
    this.saving.set(true);
    this.message.set(null);
    try {
      const saved = await this.backend.setSettings(fromForm(this.model()));
      this.setModel(saved);
      this.status.set(await this.backend.getStatus());
      this.message.set({ kind: 'ok', text: 'Settings saved.' });
      // The labels of the open buttons follow the notes app.
      void this.dir.refresh();
    } catch (e) {
      this.message.set({ kind: 'error', text: String(e) });
    } finally {
      this.saving.set(false);
    }
  }

  protected discard(): void {
    this.model.set(JSON.parse(this.saved()) as SettingsForm);
    this.message.set(null);
  }
}
