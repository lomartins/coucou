// Flow dictation, the voice models and the Notetaker, as the Coucou window and
// the pill see them (src-tauri/src/flow, speech, notes).

import { invoke } from "@tauri-apps/api/core";

const IS_TAURI = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T | null> {
  if (!IS_TAURI) return null;
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    console.error(`[coucou] ${cmd} failed`, err);
    return null;
  }
}

async function callOrThrow<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!IS_TAURI) throw new Error("not running inside Coucou");
  return invoke<T>(cmd, args);
}

export type FlowKey =
  | "right_ctrl" | "right_alt" | "right_shift" | "left_ctrl_super" | "left_ctrl" | "left_alt" | "left_shift"
  /** A shortcut of one's own: the keys in `keyCombo`. */
  | "custom";

/** A key as the pages write it: a FlowKey, "custom:AltLeft+ShiftLeft+KeyF" for
 *  a shortcut of one's own, "wayland" where the desktop holds it, "" unknown. */
export type FlowKeyId = FlowKey | `custom:${string}` | "wayland" | "";

/** The key of `prefs` as the pages write it. */
export function flowKeyId(prefs: { key: FlowKey; keyCombo?: string[] }): FlowKeyId {
  return prefs.key === "custom" ? `custom:${(prefs.keyCombo ?? []).join("+")}` : prefs.key;
}
export type Edge = "bottom" | "bottom-left" | "bottom-right" | "left" | "right";
export type Style = "verbatim" | "natural" | "polished";

export interface FlowPrefs {
  enabled: boolean;
  key: FlowKey;
  /** The keys of a shortcut of one's own (KeyboardEvent.code names), when `key` is "custom". */
  keyCombo: string[];
  edge: Edge;
  /** Hide the pill until a dictation, a call or a message needs it. */
  hidePill: boolean;
  mic: string;
  keepDays: number;
  cleanup: boolean;
  defaultStyle: Style;
  summaryEngine: "claude" | "off";
  openAtLaunch: boolean;
  /** « OK Coucou »: listen for it and answer with Claude. */
  voice: boolean;
  voiceOutput: VoiceOutput;
  voiceGender: "female" | "male";
  /** The other apps go quiet while Coucou listens to you (Windows). */
  muteOthers: boolean;
  /** One short press of the key starts hands-free dictation, instead of two. */
  oneTapHandsFree: boolean;
  /** People in a call's recording: -1 finds them by itself, 1 to 10 is that number. */
  diarizeSpeakers: number;
  /** How alike two voices must be to be one person (0.3 to 0.95): higher, fewer people. */
  diarizeThreshold: number;
  /** The voice model that tells the people apart. */
  diarizeEmbedding: EmbeddingId;
}

export type EmbeddingId = "campplus_zh_en" | "wespeaker_en_CAMpp_LM" | "titanet_small";

/** The limits the app accepts (the backend holds the same ones). */
export const DIARIZE_THRESHOLD_MIN = 0.3;
export const DIARIZE_THRESHOLD_MAX = 0.95;
export const DIARIZE_SPEAKERS_MAX = 10;

/** Sensitivity 0–100 → threshold: the more sensitive, the lower the threshold (voices are split more). */
export function thresholdFromSensitivity(sensitivity: number): number {
  const s = Math.min(100, Math.max(0, sensitivity));
  const v = DIARIZE_THRESHOLD_MAX - (s / 100) * (DIARIZE_THRESHOLD_MAX - DIARIZE_THRESHOLD_MIN);
  return Math.round(v * 100) / 100;
}

export function sensitivityFromThreshold(threshold: number): number {
  const t = Math.min(DIARIZE_THRESHOLD_MAX, Math.max(DIARIZE_THRESHOLD_MIN, threshold));
  return Math.round(((DIARIZE_THRESHOLD_MAX - t) / (DIARIZE_THRESHOLD_MAX - DIARIZE_THRESHOLD_MIN)) * 100);
}

export type ModelState =
  | { state: "missing" }
  | { state: "downloading"; fraction: number }
  | { state: "ready" }
  | { state: "failed"; error: string }
  /** A file's SHA-256 does not match (found by "Verify"). Only in a set, never in `parakeet`. */
  | { state: "corrupt"; files: string[] };

export interface ModelFileInfo {
  name: string;
  /** The model's own name, to show as it is. */
  label: string;
  role: "recognition" | "segmentation" | "embedding";
  revision: string;
  size: number;
  sha256: string;
  present: boolean;
  /** The hash was checked this session (download or "Verify"). */
  verified: boolean;
  path: string;
}

/** A set of model files: what it is, where it came from, how it is. */
export interface ModelInfo {
  id: string;
  name: string;
  version: string;
  revision: string;
  role: "recognition" | "diarization" | "embedding";
  files: ModelFileInfo[];
  state: ModelState;
  totalSize: number;
}

export interface EmbeddingInfo {
  id: EmbeddingId;
  name: string;
  setId: string;
  defaultThreshold: number;
  present: boolean;
}

export interface ModelsStatus {
  parakeet: ModelState;
  downloadMb: number;
  /** Every set with its files; absent from an older backend. */
  sets?: ModelInfo[];
  embeddings?: EmbeddingInfo[];
}

export interface FlowStatus {
  prefs: FlowPrefs;
  models: ModelsStatus;
  /** "ok", or why the key can't be watched ("wayland", "no-display"). */
  keys: string;
  /** Why the dictation key could not be watched ("empty", "unknown:Hyper", "back:listen:…"), or "". */
  keyError?: string;
  hasClaudeKey: boolean;
  mics: { name: string; default: boolean }[];
  platform: "windows" | "linux";
  autostarted: boolean;
  userName?: string | null;
}

export interface FlowEntry {
  id: string;
  date: number;
  text: string;
  app?: string | null;
  words: number;
  seconds: number;
}

export interface Totals {
  words: number;
  seconds: number;
  dictations: number;
  wordsPerMinute: number;
  minutesSaved: number;
}

export interface FlowStats {
  week: Totals;
  month: Totals;
  all: Totals;
  daily: [string, number][];
  apps: Record<string, number>;
  streak: number;
}

export interface Replacement {
  id: string;
  from: string;
  to: string;
}

export interface Snippet {
  id: string;
  trigger: string;
  text: string;
}

export interface AppStyle {
  id: string;
  name: string;
  style: Style;
}

export interface Speaker {
  id: string;
  name: string;
  color: number;
  isMe: boolean;
}

export interface NoteLine {
  id: string;
  speaker: string;
  start: number;
  end: number;
  text: string;
}

export interface Todo {
  id: string;
  text: string;
  owner?: string | null;
  due?: string | null;
  done: boolean;
}

export interface Note {
  id: string;
  title: string;
  titleEdited: boolean;
  start: number;
  end?: number | null;
  app?: string | null;
  status: "recording" | "processing" | "ready" | "failed";
  speakers: Speaker[];
  lines: NoteLine[];
  summary?: string | null;
  keyPoints: string[];
  todos: Todo[];
  error?: string | null;
  startLocal: string;
}

export interface NotesState {
  notes: Note[];
  recording: string | null;
  working: string[];
}

export interface Announcement {
  id: number;
  icon: string;
  tint: string;
  text: string;
  action?: string | null;
  actionId?: string | null;
}

export interface PillState {
  phase: "idle" | "listening" | "thinking" | "locked" | "copied" | "failed" | "pastedAgain";
  edge: Edge;
  /** "wayland" where the desktop holds the shortcut. */
  key: FlowKeyId;
  noteStartedAt: number | null;
  announcement: Announcement | null;
  enabled: boolean;
  /** « OK Coucou » is talking with you. */
  voice: VoiceView | null;
}

export interface VoiceView {
  phase: "listening" | "thinking" | "speaking";
  heard: string;
  answer: string;
}

export type VoiceOutput = "system" | "elevenlabs" | "off";

export const FlowBridge = {
  status: () => call<FlowStatus>("flow_status"),
  /** The Coucou window is on screen (shown, not minimised); `hub-visible` tells when it changes. */
  hubShown: () => call<boolean>("hub_shown"),
  /** `null` when saved; otherwise the reason the shortcut was refused ("empty", "too_long", "unknown:Hyper", "no_modifier"). */
  setPrefs: async (prefs: FlowPrefs): Promise<string | null> => {
    if (!IS_TAURI) return null;
    try {
      await invoke("flow_set_prefs", { prefs });
      return null;
    } catch (err) {
      console.error("[coucou] flow_set_prefs refused", err);
      return String(err);
    }
  },
  history: () => call<FlowEntry[]>("flow_history"),
  deleteEntry: (id: string) => callOrThrow<void>("flow_delete", { id }),
  clear: (everything: boolean) => callOrThrow<void>("flow_clear", { everything }),
  stats: () => call<FlowStats>("flow_stats"),
  words: () => call<{ words: string[]; replacements: Replacement[] }>("flow_words"),
  setWords: (words: { words: string[]; replacements: Replacement[] }) => callOrThrow<void>("flow_set_words", { words }),
  snippets: () => call<Snippet[]>("flow_snippets"),
  setSnippets: (snippets: Snippet[]) => callOrThrow<void>("flow_set_snippets", { snippets }),
  styles: () => call<AppStyle[]>("flow_styles"),
  setStyles: (styles: AppStyle[]) => callOrThrow<void>("flow_set_styles", { styles }),
  runningApps: () => call<{ id: string; name: string }[]>("flow_running_apps"),
  copy: (text: string) => call<boolean>("flow_copy", { text }),
  pasteAgain: () => call<void>("flow_paste_again"),
  download: () => call<void>("flow_models_download"),
  removeModels: () => call<void>("flow_models_remove"),
  /** Rehash the files of one set (or all of them) and say which do not match. */
  verifyModels: (setId?: string) => call<ModelsStatus>("flow_models_verify", { setId: setId ?? null }),

  notes: () => call<NotesState>("notes_state"),
  startNote: () => callOrThrow<string>("notes_start"),
  stopNote: () => call<void>("notes_stop"),
  renameNote: (id: string, title: string) => call<void>("notes_rename", { id, title }),
  renameSpeaker: (id: string, speaker: string, name: string) => call<void>("notes_rename_speaker", { id, speaker, name }),
  toggleTodo: (id: string, todo: string) => call<void>("notes_toggle_todo", { id, todo }),
  deleteNote: (id: string) => call<void>("notes_delete", { id }),
  summarize: (id: string) => call<void>("notes_summarize", { id }),
  retryNote: (id: string) => call<void>("notes_retry", { id }),
  markdown: (id: string) => call<string>("notes_markdown", { id }),
  exportNote: (id: string) => callOrThrow<string | null>("notes_export", { id }),

  pillState: () => call<PillState>("pill_state"),
  pillHot: (rects: [number, number, number, number][]) => call<void>("pill_hot", { rects }),
  pillHover: (inside: boolean) => call<void>("pill_hover", { inside }),
  pillAction: (action: string, id?: number) => call<void>("pill_action", { action, id: id ?? null }),
  /** The pill has said what « OK Coucou » answered. */
  voiceDone: (id: number) => call<void>("voice_done", { id, text: null }),
  /** speech-dispatcher or espeak-ng, where the webview has no voice. */
  sayNative: (text: string, lang: string | null) => call<boolean>("voice_say_native", { text, lang }),
};

/** One colour per person in a call: you first, then the others. */
export const SPEAKER_COLORS = ["#3B9EFF", "#34D399", "#A78BFA", "#F7B32B", "#F472B6", "#22D3EE"];

export function speakerColor(index: number): string {
  return SPEAKER_COLORS[Math.max(0, index) % SPEAKER_COLORS.length];
}

/** 75 → "1:15", 3725 → "1:02:05". */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  if (s >= 3600) return `${Math.floor(s / 3600)}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}`;
  return `${Math.floor(s / 60)}:${two(s % 60)}`;
}
