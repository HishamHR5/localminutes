import { Service } from '@angular/core';
import { convertFileSrc, invoke, isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

import type {
  ActionItemInfo,
  AppStatus,
  AskDone,
  AskToken,
  MeetingDetail,
  MeetingItem,
  OpenMeeting,
  PersonItem,
  SearchResult,
  TranscriptLine,
  ConsentRequest,
  DownloadProgress,
  ErrorEvent,
  IndexReport,
  MeetingProcessed,
  AsrModel,
  PipelineProgress,
  RecordingLevels,
  RecordingState,
  Settings,
  SpeechModels,
  SummaryModels,
} from './generated/types';

/** Event names and payloads (section 15). Same names as `lm_core::types::events`. */
export interface BackendEvents {
  recording_state_changed: RecordingState;
  consent_requested: ConsentRequest;
  pipeline_progress: PipelineProgress;
  meeting_processed: MeetingProcessed;
  vault_changed: null;
  model_download_progress: DownloadProgress;
  error: ErrorEvent;
  ask_token: AskToken;
  ask_done: AskDone;
  open_meeting: OpenMeeting;
  recording_levels: RecordingLevels;
  models_changed: null;
  /** Show a page of the main window, for example "models". */
  navigate: string;
}

export type SearchMode = 'text' | 'semantic';

/**
 * Typed wrapper for the Tauri commands (section 15).
 * The payload types come from Rust (`generated/types.ts`, made by `cargo test`).
 * Commands reject with a readable message string.
 */
@Service()
export class Backend {
  /** `false` when the page runs in a normal browser (`ng serve` without Tauri). */
  readonly available = isTauri();

  getStatus(): Promise<AppStatus> {
    return invoke<AppStatus>('get_status');
  }

  getSettings(): Promise<Settings> {
    return invoke<Settings>('get_settings');
  }

  /** Validates and saves. Rejects with a message string when the settings are not valid. */
  setSettings(settings: Settings): Promise<Settings> {
    return invoke<Settings>('set_settings', { settings });
  }

  startRecording(): Promise<string> {
    return invoke<string>('start_recording');
  }

  stopRecording(): Promise<string | null> {
    return invoke<string | null>('stop_recording');
  }

  getConsent(): Promise<ConsentRequest | null> {
    return invoke<ConsentRequest | null>('get_consent');
  }

  answerConsent(record: boolean): Promise<void> {
    return invoke<void>('answer_consent', { record });
  }

  /** Without an id: the last meeting. */
  reprocessMeeting(lmId: string | null = null): Promise<void> {
    return invoke<void>('reprocess_meeting', { lmId });
  }

  // ------------------------------------------------------------ models page

  listSpeechModels(): Promise<SpeechModels> {
    return invoke<SpeechModels>('list_speech_models');
  }

  /** Starts the download (only on a click). Progress comes as `model_download_progress` events. */
  downloadSpeechModel(id: AsrModel): Promise<void> {
    return invoke<void>('download_speech_model', { id });
  }

  deleteSpeechModel(id: AsrModel): Promise<SpeechModels> {
    return invoke<SpeechModels>('delete_speech_model', { id });
  }

  deleteSpeechSharedParts(): Promise<SpeechModels> {
    return invoke<SpeechModels>('delete_speech_shared_parts');
  }

  selectSpeechModel(id: AsrModel): Promise<SpeechModels> {
    return invoke<SpeechModels>('select_speech_model', { id });
  }

  listSummaryModels(): Promise<SummaryModels> {
    return invoke<SummaryModels>('list_summary_models');
  }

  /** Starts the download (only on a click). Progress comes as `model_download_progress` events. */
  downloadSummaryModel(name: string): Promise<void> {
    return invoke<void>('download_summary_model', { name });
  }

  deleteSummaryModel(name: string): Promise<SummaryModels> {
    return invoke<SummaryModels>('delete_summary_model', { name });
  }

  /** Opens the folder for the model files (`.gguf`) of the user in Finder. */
  openOwnModelsFolder(): Promise<void> {
    return invoke<void>('open_own_models_folder');
  }

  selectSummaryModel(name: string): Promise<SummaryModels> {
    return invoke<SummaryModels>('select_summary_model', { name });
  }

  /** The running download, or `null`. */
  currentDownload(): Promise<DownloadProgress | null> {
    return invoke<DownloadProgress | null>('current_download');
  }

  cancelDownload(): Promise<void> {
    return invoke<void>('cancel_download');
  }

  rebuildIndex(): Promise<IndexReport> {
    return invoke<IndexReport>('rebuild_index');
  }

  /** Without an id: the last meeting. */
  openInObsidian(lmId: string | null = null): Promise<void> {
    return invoke<void>('open_in_obsidian', { lmId });
  }

  openSettingsWindow(): Promise<void> {
    return invoke<void>('open_settings_window');
  }

  // ------------------------------------------------------------ review window

  listMeetings(query: string | null = null): Promise<MeetingItem[]> {
    return invoke<MeetingItem[]>('list_meetings', { query });
  }

  getMeeting(lmId: string): Promise<MeetingDetail> {
    return invoke<MeetingDetail>('get_meeting', { lmId });
  }

  /** Moves the notes to the vault trash and the audio to the app trash. Returns a message. */
  deleteMeeting(lmId: string): Promise<string> {
    return invoke<string>('delete_meeting', { lmId });
  }

  /** Gives the meeting a new title. Returns a message when the note file keeps its name. */
  renameMeeting(lmId: string, title: string): Promise<string | null> {
    return invoke<string | null>('rename_meeting', { lmId, title });
  }

  getTranscript(lmId: string): Promise<TranscriptLine[]> {
    return invoke<TranscriptLine[]>('get_transcript', { lmId });
  }

  /** The file of your track for the player: your voice is as loud as the other voices. */
  getVoiceAudio(lmId: string): Promise<string | null> {
    return invoke<string | null>('get_voice_audio', { lmId });
  }

  listPeople(): Promise<PersonItem[]> {
    return invoke<PersonItem[]>('list_people');
  }

  renamePerson(lmPersonId: string, name: string): Promise<void> {
    return invoke<void>('rename_person', { lmPersonId, name });
  }

  /** Joins person `from` into person `into`. */
  mergePeople(from: string, into: string): Promise<void> {
    return invoke<void>('merge_people', { from, into });
  }

  search(query: string, mode: SearchMode): Promise<SearchResult[]> {
    return invoke<SearchResult[]>('search', { query, mode });
  }

  listActionItems(owner: string | null, openOnly: boolean): Promise<ActionItemInfo[]> {
    return invoke<ActionItemInfo[]>('list_action_items', { owner, openOnly });
  }

  setActionDone(lmId: string, aiId: string, done: boolean): Promise<void> {
    return invoke<void>('set_action_done', { lmId, aiId, done });
  }

  /** `due` is `YYYY-MM-DD`. `null`: no owner, no date. */
  editAction(lmId: string, aiId: string, task: string, owner: string | null, due: string | null): Promise<void> {
    return invoke<void>('edit_action', { lmId, aiId, task, owner, due });
  }

  /** Deletes the task from the meeting note. `restoreAction` puts it back. */
  deleteAction(lmId: string, aiId: string): Promise<void> {
    return invoke<void>('delete_action', { lmId, aiId });
  }

  restoreAction(lmId: string, aiId: string): Promise<void> {
    return invoke<void>('restore_action', { lmId, aiId });
  }

  /** Returns the conversation id. The answer comes as an `ask_done` event. */
  ask(question: string, conversationId: string | null): Promise<string> {
    return invoke<string>('ask', { question, conversationId });
  }

  /** Saves an answer in `<vault>/Questions/`. Returns the Obsidian link. */
  saveAnswer(question: string, answer: string): Promise<string | null> {
    return invoke<string | null>('save_answer', { question, answer });
  }

  /** Makes ~/Documents/LocalMinutes Notes (no Obsidian). Returns its path. */
  createNotesFolder(): Promise<string> {
    return invoke<string>('create_notes_folder');
  }

  openObsidianLink(uri: string): Promise<void> {
    return invoke<void>('open_obsidian_link', { uri });
  }

  /** Shows the Models page of the main window. */
  openModelsPage(): Promise<void> {
    return invoke<void>('open_models_page');
  }

  openReviewWindow(): Promise<void> {
    return invoke<void>('open_review_window');
  }

  /** A URL that the audio element can play (asset protocol, this Mac only). */
  fileUrl(path: string): string {
    return convertFileSrc(path);
  }

  on<K extends keyof BackendEvents>(event: K, handler: (payload: BackendEvents[K]) => void): Promise<UnlistenFn> {
    return listen<BackendEvents[K]>(event, (e) => handler(e.payload));
  }
}
