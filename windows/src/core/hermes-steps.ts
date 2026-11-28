// What the island says about a Hermes agent, in words.
//
// The step line used to be a raw tool name and the start of a shell command. It is
// now the sentence the agent writes before it calls tools, the task it is on, or a
// short phrase for the tool. This file only decides the words: no island, no state,
// no translation. The caller hands in the (already translated) verbs, so it can be
// tested without a window.

import { fileName } from "./diff";

/** A step line from a comment or a task is cut to this many characters. */
export const COMMENT_MAX = 90;
export const TASK_MAX = 70;
const SEARCH_MAX = 40;
const GOAL_MAX = 60;
const NAME_MAX = 40;

/** A comment or a task line keeps the tool steps away for this long. */
export const WORDS_HOLD_MS = 20_000;

/** The tool the plugin names when Hermes asks for an approval: shown as it always was. */
export function isApprovalPending(tool: string): boolean {
  return tool.startsWith("⏳");
}

function cut(text: string, max: number): string {
  const chars = [...text];
  return chars.length > max ? `${chars.slice(0, max - 1).join("").trimEnd()}…` : text;
}

function oneLine(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

// ── What the agent says ───────────────────────────────────────────────────────

/** Markdown marks that mean nothing on a ticker line. */
function stripMarkdown(line: string): string {
  return line
    .replace(/^\s*(?:[-+*]\s+|>\s+)/, "")
    .replace(/^\s*#+\s*/, "")
    .replace(/[*`]/g, "");
}

/** Words that end in a full stop without ending the sentence. */
const ABBREVIATIONS = new Set(["e.g", "i.e", "etc", "vs", "cf", "approx"]);

/** Where the first sentence of `plain` ends (index after its last character). */
function sentenceEnd(plain: string): number {
  for (const m of plain.matchAll(/[.!?…。！？](?=\s|$)/g)) {
    const at = m.index ?? 0;
    if (m[0] === ".") {
      const word = plain.slice(0, at).split(/\s/).pop()?.toLowerCase() ?? "";
      // "e.g. the config" and a lone letter ("step A. Then") are not the end.
      if (ABBREVIATIONS.has(word) || /^\p{L}$/u.test(word)) continue;
    }
    return at + 1;
  }
  return plain.length;
}

/**
 * The step line for a comment: its first sentence or first line, whichever ends first,
 * without markdown, on one line, cut with an ellipsis. `null` when nothing is left.
 */
export function commentaryLine(message: unknown): string | null {
  if (typeof message !== "string") return null;
  // The first line with something on it: a blank line or a bare fence is not the sentence.
  const firstLine = message.split(/\r?\n/).find((l) => stripMarkdown(l).trim() !== "") ?? "";
  const plain = oneLine(stripMarkdown(firstLine));
  if (!plain) return null;
  return cut(plain.slice(0, sentenceEnd(plain)), COMMENT_MAX) || null;
}

// ── The task list ─────────────────────────────────────────────────────────────

export interface TodoItem {
  id: string;
  /** What the task is. */
  content: string;
  /** Claude Code's present-tense form of an item being worked on. */
  activeForm: string;
  status: string;
}

/** The items of a task list, or `null` when `raw` is not a list of them. */
export function parseTodos(raw: unknown): TodoItem[] | null {
  if (!Array.isArray(raw)) return null;
  const str = (v: unknown) => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");
  return raw
    .filter((x): x is Record<string, unknown> => typeof x === "object" && x !== null)
    .slice(0, 40)
    .map((x) => ({ id: str(x.id), content: str(x.content), activeForm: str(x.activeForm), status: str(x.status) }));
}

/** Where a task list stands: which item is being worked on, and how far along. */
export interface Progress {
  /** 1-based place of the item among the items that are not cancelled; the count when all are done. */
  position: number;
  /** How many items are not cancelled. */
  count: number;
  /** The item being worked on; `null` when every item is completed or cancelled. */
  current: TodoItem | null;
}

/** The item being worked on is the first in progress, else the first pending. */
export function progressOf(items: TodoItem[]): Progress | null {
  const live = items.filter((i) => i.status !== "cancelled");
  if (live.length === 0) return null;
  const at = live.findIndex((i) => i.status === "in_progress");
  const index = at >= 0 ? at : live.findIndex((i) => i.status === "pending");
  if (index < 0) return { position: live.length, count: live.length, current: null };
  return { position: index + 1, count: live.length, current: live[index] };
}

/**
 * `Tasks 2/5 · Update the unit tests`, or `Tasks 5/5` when nothing is left to do.
 * `label` is the translated word. Claude Code's item in progress reads in its own
 * `activeForm` when it has one.
 */
export function tasksLine(label: string, progress: Progress): string {
  const head = `${label} ${progress.position}/${progress.count}`;
  const item = progress.current;
  if (!item) return head;
  const spoken = item.status === "in_progress" && item.activeForm ? item.activeForm : item.content;
  const words = cut(oneLine(spoken), TASK_MAX);
  return words ? `${head} · ${words}` : head;
}

/** Which item a progress points at, so the same one is not said twice. */
function itemKey(progress: Progress): string {
  const item = progress.current;
  return item ? `${item.id}|${item.content}` : `done|${progress.count}`;
}

/** How many sessions' task lists are remembered: the oldest is dropped past this. */
export const MAX_TASK_SESSIONS = 50;

/** Per session, the item last said. */
const said = new Map<string, string>();

/**
 * Remembers which item a session is on. Returns the step line when the item being
 * worked on is not the one last said (or none was said yet), else `null`: a list sent
 * again unchanged, or one with nothing in it, adds nothing.
 */
export function noteTasks(session: string, items: TodoItem[], label: string): string | null {
  const progress = progressOf(items);
  if (!progress) return null;
  const key = itemKey(progress);
  const before = said.get(session);
  // Said again counts as the newest, so a live session is never the one dropped.
  said.delete(session);
  said.set(session, key);
  while (said.size > MAX_TASK_SESSIONS) {
    const oldest = said.keys().next().value;
    if (oldest === undefined) break;
    said.delete(oldest);
  }
  return before === key ? null : tasksLine(label, progress);
}

/** A session is over: its list goes. */
export function forgetTasks(session: string) {
  said.delete(session);
}

// ── The tools, in words ───────────────────────────────────────────────────────

/** The translated words a tool line is made of. */
export interface Verbs {
  runsCommand: string;
  reads: string;
  readsSkill: string;
  writes: string;
  edits: string;
  searches: string;
  searchesWeb: string;
  fetches: string;
  agent: string;
}

type Args = Record<string, unknown>;

const isArgs = (v: unknown): v is Args => typeof v === "object" && v !== null && !Array.isArray(v);
const text = (v: unknown): string => (typeof v === "string" ? oneLine(v) : "");

/** `Verb · detail`, or the verb alone when there is no detail. */
function line(verb: string, detail: string, max: number): string {
  const d = cut(detail, max);
  return d ? `${verb} · ${d}` : verb;
}

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "").split(/[/?#]/)[0];
  }
}

/**
 * A tool's name as words: `mcp_` and the server part are dropped when the tool part
 * repeats it (`mcp_figma_figma_get_node` → `figma get node`), underscores become spaces.
 */
export function readableName(name: string): string {
  let words = name.replace(/^mcp_/, "").split(/_+/).filter(Boolean);
  for (let k = 1; k * 2 <= words.length; k++) {
    if (words.slice(0, k).join("_") === words.slice(k, 2 * k).join("_")) {
      words = words.slice(k);
      break;
    }
  }
  return cut(oneLine(words.join(" ")), NAME_MAX);
}

/** Tools whose call tells nothing: looking one up in the catalog. */
const SILENT = new Set(["tool_search", "tool_describe"]);

/** Tools that are the task list: its words come from the list, not from here. */
export function isTaskTool(tool: string): boolean {
  return tool === "todo_list" || tool === "TodoWrite";
}

/**
 * The step line for one tool call, or `null` for no step at all (a catalog lookup,
 * the task list, a bridge call with nothing inside). Arguments of a command are
 * never shown; a file is shown by its name.
 */
export function toolWords(tool: string, input: unknown, verbs: Verbs, depth = 0): string | null {
  const args: Args = isArgs(input) ? input : {};
  if (SILENT.has(tool) || isTaskTool(tool)) return null;
  switch (tool) {
    case "tool_call": {
      const first = Array.isArray(args.calls) ? args.calls[0] : null;
      if (!isArgs(first) || typeof first.name !== "string" || depth > 0) return null;
      return toolWords(first.name, first.arguments, verbs, depth + 1);
    }
    case "terminal":
    case "process":
    case "process_manage":
    case "execute_code":
      return verbs.runsCommand;
    case "read_file":
      return line(verbs.reads, fileName(text(args.path)), NAME_MAX * 2);
    case "write_file":
      return line(verbs.writes, fileName(text(args.path)), NAME_MAX * 2);
    case "patch":
      return line(verbs.edits, fileName(text(args.path)), NAME_MAX * 2);
    case "search_files":
      return line(verbs.searches, text(args.pattern), SEARCH_MAX);
    case "web_search":
      return line(verbs.searchesWeb, text(args.query), SEARCH_MAX);
    case "web_extract": {
      const first = Array.isArray(args.urls) ? text(args.urls[0]) : "";
      return line(verbs.fetches, first ? hostOf(first) : "", NAME_MAX);
    }
    case "delegate_task": {
      const tasks = Array.isArray(args.tasks) ? args.tasks : [];
      const goal = isArgs(tasks[0]) ? text(tasks[0].goal) : text(args.goal);
      return line(verbs.agent, goal, GOAL_MAX);
    }
    case "skill_view":
      return line(verbs.readsSkill, text(args.name), NAME_MAX);
    default:
      return readableName(tool) || null;
  }
}

// ── Words hold the line ───────────────────────────────────────────────────────

let clock: () => number = () => Date.now();
const spoke = new Map<string, number>();

/** Tests set the time source so they never sleep; `null` puts the real one back. */
export function setStepClock(now: (() => number) | null) {
  clock = now ?? (() => Date.now());
}

/** A comment or a task line was just written on this pill. */
export function markWords(pill: string) {
  spoke.set(pill, clock());
}

/**
 * Whether tool steps keep away from this pill: its newest comment or task line is
 * younger than WORDS_HOLD_MS. A long silent run shows its tools again.
 */
export function wordsHold(pill: string): boolean {
  const at = spoke.get(pill);
  return at !== undefined && clock() - at < WORDS_HOLD_MS;
}

/** The pill's session is over: nothing holds the next one's tools. */
export function forgetWords(pill: string) {
  spoke.delete(pill);
}
