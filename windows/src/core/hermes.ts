// Which Hermes sessions live in the Hermes desktop app rather than in a terminal,
// and the one place that decides what "open this session" does for any pill.
//
// Hermes keeps one pill, so where a session lives is told per session: the Hermes
// plugin says `desktop` or `cli` at SessionStart. A session that began before Coucou
// started never says it again, and the setting decides for it.

import { Bridge } from "./bridge";
import { State, type AgentTask, type Settings } from "./state";

export const HERMES_ID = "agent_hermes";
export const CLAUDE_DESKTOP_ID = "agent_claude-desktop";

/** How many sessions are remembered: the oldest is dropped past this. */
export const MAX_HERMES_SESSIONS = 50;

const platforms = new Map<string, string>();

/** Remembers what a Hermes session said at SessionStart (`desktop`, `cli`, `tui`, `telegram`…). */
export function noteHermesPlatform(sessionId: string | null | undefined, platform: string | null | undefined) {
  if (!sessionId || !platform) return;
  // Said again: it counts as the newest, so a live session is never the one dropped.
  platforms.delete(sessionId);
  platforms.set(sessionId, platform);
  while (platforms.size > MAX_HERMES_SESSIONS) {
    const oldest = platforms.keys().next().value;
    if (oldest === undefined) break;
    platforms.delete(oldest);
  }
}

/**
 * Whether this Hermes session lives in the Hermes app. A session that said `desktop` does,
 * one that said `cli` or `tui` does not; any other (unknown, or a gateway such as telegram)
 * follows the setting.
 */
export function hermesInApp(sessionId: string | null | undefined, settings: Pick<Settings, "hermesApp">): boolean {
  const said = sessionId ? platforms.get(sessionId) : undefined;
  if (said === "desktop") return true;
  if (said === "cli" || said === "tui") return false;
  return settings.hermesApp === "desktop";
}

/**
 * What "open this session" does: the Claude app for a Claude Desktop session, the Hermes
 * app for a Hermes session that lives there (the terminal if it could not be opened), the
 * session's own window or its folder in an editor for everything else.
 */
export function openSessionOf(task: AgentTask | null | undefined) {
  if (task?.id === CLAUDE_DESKTOP_ID) {
    void Bridge.openClaudeDesktop();
    return;
  }
  const inTerminal = () => void Bridge.openSession(task?.sessionId ?? null, task?.sessionCwd ?? null);
  if (task?.id === HERMES_ID && hermesInApp(task.sessionId, State.settings)) {
    void Bridge.openHermesDesktop(task.sessionId ?? null).then((opened) => {
      if (opened === false) inTerminal();
    });
    return;
  }
  inTerminal();
}
