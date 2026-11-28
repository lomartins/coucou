// A new Claude Code session from the island, and a file dropped on a session —
// the pure part of SessionLauncher.swift / LaunchScript.swift / SessionDrop.swift.
//
// The projects offered are the folders Claude Code sessions ran in (from the
// hooks), most recent first, ten at most, never the home folder or a root.
// They are a per-install convenience, so the webview's storage keeps them:
// lost, the list fills again with the next sessions. The terminal itself is
// opened by Rust (src-tauri/src/launch.rs).

import type { AgentTask, Settings } from "./state";
import { CLAUDE_DESKTOP_ID, HERMES_ID } from "./hermes";
import { HOST_OS } from "./pills";
import { t } from "../i18n/i18n";

export const MAX_PROJECTS = 10;

/** The home folder, as the launcher names it: Rust knows where it is (launch.rs). */
export const HOME_FOLDER = "~";

const PROJECTS_KEY = "coucou.launch.projects";
const FOLDER_KEY = "coucou.launch.folder";

/** The folder without its trailing separators ("C:\" and "/" stay as they are). */
export function normalizeFolder(path: string): string {
  let p = path.trim();
  while (p.length > 1 && /[\\/]$/.test(p) && !/^[A-Za-z]:\\$/.test(p)) p = p.slice(0, -1);
  return p;
}

/** A root ("/", "C:\", "C:") or a home folder (/home/me, /root, C:\Users\me): never a project. */
export function isRootOrHome(path: string): boolean {
  const p = normalizeFolder(path);
  return (
    p === "/" ||
    /^[A-Za-z]:\\?$/.test(p) ||
    /^\/(?:home|Users)\/[^/]+$/.test(p) ||
    p === "/root" ||
    /^[A-Za-z]:\\Users\\[^\\]+$/i.test(p)
  );
}

/**
 * Projects, most recent first: `folder` in front, no duplicate (letter case
 * ignored on Windows, where paths ignore it), ten at most. The home folder,
 * a root, or a relative path leaves the list as it is.
 */
export function rememberProject(folder: string, list: readonly string[], windows: boolean, max = MAX_PROJECTS): string[] {
  const path = normalizeFolder(folder);
  const absolute = path.startsWith("/") || /^[A-Za-z]:\\/.test(path) || path.startsWith("\\\\");
  if (!path || !absolute || isRootOrHome(path)) return [...list];
  const same = (a: string) => (windows ? a.toLowerCase() === path.toLowerCase() : a === path);
  return [path, ...list.filter((p) => !same(p))].slice(0, max);
}

/** The name shown for a project: its last folder name. */
export function projectName(path: string): string {
  const p = normalizeFolder(path);
  return p.split(/[\\/]/).filter(Boolean).pop() ?? p;
}

function read(key: string): string | null {
  try {
    return window.localStorage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  try {
    window.localStorage?.setItem(key, value);
  } catch {
    // Storage refused: the list fills again with the next sessions.
  }
}

function readProjects(): string[] {
  try {
    const list = JSON.parse(read(PROJECTS_KEY) ?? "[]");
    return Array.isArray(list) ? list.filter((p): p is string => typeof p === "string").slice(0, MAX_PROJECTS) : [];
  } catch {
    return [];
  }
}

/** The projects and the one the next session starts in (SessionLauncher). */
export class Launcher {
  projects: string[];
  folder: string | null;
  private readonly windows: boolean;

  constructor(windows: boolean) {
    this.windows = windows;
    this.projects = readProjects();
    // Home until a folder is chosen: a session can always start, with no project
    // picked yet, and an agent that works across the whole machine starts there anyway.
    this.folder = read(FOLDER_KEY) || HOME_FOLDER;
  }

  /** Each Claude Code session teaches it a project. */
  remember(folder: string) {
    const list = rememberProject(folder, this.projects, this.windows);
    if (list.join("\n") !== this.projects.join("\n")) {
      this.projects = list;
      write(PROJECTS_KEY, JSON.stringify(list));
    }
  }

  /** The folder the next session starts in; a folder picked elsewhere joins the list. */
  choose(folder: string) {
    // Home is never a project of the list: it has its own row in the menu.
    if (folder !== HOME_FOLDER) this.remember(folder);
    this.folder = normalizeFolder(folder);
    write(FOLDER_KEY, this.folder);
  }
}

/**
 * The agent a new session starts: the main pill's own tool, Claude Code for any other main
 * pill. Hermes starts in your terminal, or in the Hermes app when Settings says so.
 */
export type LaunchAgent = "claude" | "hermes" | "hermes-desktop";

export function launchAgent(mainPillId: string, settings: Pick<Settings, "hermesApp">): LaunchAgent {
  if (mainPillId !== HERMES_ID) return "claude";
  return settings.hermesApp === "desktop" ? "hermes-desktop" : "hermes";
}

/**
 * What the launch card and its tab say, for `agent`. Each literal is the
 * argument of its own t(), which is how the i18n test finds the keys.
 */
export function launchTexts(agent: LaunchAgent): { title: string; ask: string; hint: string } {
  switch (agent) {
    case "hermes-desktop":
      return {
        title: t("New Hermes session"),
        ask: t("What should Hermes do?"),
        hint: t("Opens a new session in the Hermes app, with your words ready to send."),
      };
    case "hermes":
      return {
        title: t("New Hermes session"),
        ask: t("What should Hermes do?"),
        hint: t("Opens your terminal in the project, with Hermes and your words."),
      };
    default:
      return {
        title: t("New Claude Code session"),
        ask: t("What should Claude do?"),
        hint: t("Opens your terminal in the project, with Claude Code and your words."),
      };
  }
}

/** The one launcher of this window. */
export const Launch = new Launcher(HOST_OS === "windows");

// ── Drop on a session ─────────────────────────────────────────────────────────


/** Sessions offered while a file is dragged over the island: three at most. */
export const MAX_DROP_TARGETS = 3;

/** The pills a file can go to: those with a session in a terminal or an editor. */
export function dropTargets(tasks: readonly AgentTask[]): AgentTask[] {
  return tasks.filter((t) => !!t.sessionId && t.id !== CLAUDE_DESKTOP_ID).slice(0, MAX_DROP_TARGETS);
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * Where the list sits on the drop card, in island points (the card is
 * 10…630 × 42…166): on its right, 22 from the edge, 150 wide, centred
 * vertically — the Mac's SessionDropTargets.
 */
export const DROP_LIST = { right: 608, w: 150, titleH: 14, rowH: 22, gap: 5, centreY: 104 } as const;

export function dropTargetsLayout(count: number): { title: Rect; rows: Rect[] } {
  const n = Math.max(0, Math.min(count, MAX_DROP_TARGETS));
  const { right, w, titleH, rowH, gap, centreY } = DROP_LIST;
  const height = titleH + n * (gap + rowH);
  const top = Math.round(centreY - height / 2);
  const x = right - w;
  const rows = Array.from({ length: n }, (_, i) => ({ x, y: top + titleH + gap + i * (rowH + gap), w, h: rowH }));
  return { title: { x, y: top, w, h: titleH }, rows };
}

/** The row under the pointer (island points), with 4 points of slack, or null. */
export function dropTargetAt(x: number, y: number, count: number): number | null {
  const rows = dropTargetsLayout(count).rows;
  const i = rows.findIndex((r) => x >= r.x - 4 && x <= r.x + r.w + 4 && y >= r.y - 4 && y <= r.y + r.h + 4);
  return i >= 0 ? i : null;
}

/** Where the drop card's text must stop so it never runs under the list. */
export const DROP_TEXT_RIGHT_WITH_LIST = DROP_LIST.right - DROP_LIST.w - 12;
