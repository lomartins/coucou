// Which Hermes sessions live in the Hermes app (src/core/hermes.ts), what "open this
// session" does for each pill, and the finished card's button, driven through the real
// bridge: the commands the island invokes are what is read.

import { beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { installFakeDom } from "./fakedom.mjs";
import { calls, internals, sent } from "./tauri.mjs";

installFakeDom();
// Building every view (to reach the finished card) registers a few window listeners.
globalThis.addEventListener ??= () => {};
globalThis.removeEventListener ??= () => {};

const { HERMES_ID, MAX_HERMES_SESSIONS, hermesInApp, noteHermesPlatform, openSessionOf } = await import("../src/core/hermes.ts");
const { DEFAULT_SETTINGS, State } = await import("../src/core/state.ts");
const { buildViews } = await import("../src/views/views.ts");
const { h } = await import("../src/views/dom.ts");

// The finished card reads its button's label through firstElementChild, which the shared
// fake DOM lacks. Added here only: other test files run in their own process, and some
// of them are written for a fake without it.
Object.defineProperty(h("div").constructor.prototype, "firstElementChild", {
  get() {
    return this.children[0] ?? null;
  },
});

let answers;
const plainInvoke = internals.invoke;
internals.invoke = async (cmd, args) => {
  const result = await plainInvoke(cmd, args);
  return cmd in answers ? answers[cmd] : result;
};
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

const cli = { hermesApp: "cli" };
const desktop = { hermesApp: "desktop" };

beforeEach(() => {
  calls.length = 0;
  answers = {};
  State.settings = { ...DEFAULT_SETTINGS };
});

const session = (n) => `local-${String(n).padStart(4, "0")}`;
const pill = (id, sessionId = "s1", sessionCwd = "/srv/app") => ({ id, name: id, sessionId, sessionCwd });

// ── Where a session lives ─────────────────────────────────────────────────────

test("the setting is the terminal until the user picks the Hermes app", () => {
  assert.equal(DEFAULT_SETTINGS.hermesApp, "cli");
});

test("a session that said desktop is in the app, whatever the setting", () => {
  noteHermesPlatform("d1", "desktop");
  assert.equal(hermesInApp("d1", cli), true);
  assert.equal(hermesInApp("d1", desktop), true);
});

test("a session that said cli or tui is in a terminal, whatever the setting", () => {
  noteHermesPlatform("c1", "cli");
  noteHermesPlatform("t1", "tui");
  for (const id of ["c1", "t1"]) {
    assert.equal(hermesInApp(id, cli), false, id);
    assert.equal(hermesInApp(id, desktop), false, id);
  }
});

test("an unknown session, or a gateway such as telegram, follows the setting", () => {
  noteHermesPlatform("g1", "telegram");
  for (const id of ["never-seen", "g1", "", null, undefined]) {
    assert.equal(hermesInApp(id, desktop), true, String(id));
    assert.equal(hermesInApp(id, cli), false, String(id));
  }
  // Anything but "desktop" in the setting reads as the terminal.
  assert.equal(hermesInApp("never-seen", { hermesApp: "Desktop" }), false);
  assert.equal(hermesInApp("never-seen", {}), false);
});

test("a session says it again and the new answer counts; nothing is remembered without both", () => {
  noteHermesPlatform("r1", "cli");
  noteHermesPlatform("r1", "desktop");
  assert.equal(hermesInApp("r1", cli), true);
  noteHermesPlatform("", "desktop");
  noteHermesPlatform("x1", undefined);
  assert.equal(hermesInApp("x1", desktop), true, "x1 is unknown, so the setting decides");
  assert.equal(hermesInApp("x1", cli), false);
});

test("fifty sessions are remembered, the oldest is dropped", () => {
  assert.equal(MAX_HERMES_SESSIONS, 50);
  for (let i = 0; i < 51; i++) noteHermesPlatform(session(i), "desktop");
  // The first one is forgotten, so the setting decides for it again; the others are still known.
  assert.equal(hermesInApp(session(0), cli), false);
  for (let i = 1; i < 51; i++) assert.equal(hermesInApp(session(i), cli), true, session(i));
});

test("a session heard from again is not the one dropped", () => {
  for (let i = 100; i < 150; i++) noteHermesPlatform(session(i), "desktop");
  noteHermesPlatform(session(100), "desktop");
  noteHermesPlatform(session(150), "desktop");
  assert.equal(hermesInApp(session(100), cli), true);
  assert.equal(hermesInApp(session(101), cli), false);
});

// ── What "open this session" does ─────────────────────────────────────────────

test("the Claude Desktop pill opens the Claude app", () => {
  openSessionOf(pill("agent_claude-desktop"));
  assert.equal(sent("open_claude_desktop").length, 1);
  assert.deepEqual(sent("open_session"), []);
  assert.deepEqual(sent("open_hermes_desktop"), []);
});

test("Hermes in the app opens the app on that session, and the terminal is left alone", async () => {
  noteHermesPlatform("open-d1", "desktop");
  answers.open_hermes_desktop = true;
  openSessionOf(pill(HERMES_ID, "open-d1"));
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), [{ sessionId: "open-d1" }]);
  assert.deepEqual(sent("open_session"), []);
});

test("Hermes in the app, when it could not be opened, falls back to the session's terminal", async () => {
  noteHermesPlatform("open-d2", "desktop");
  answers.open_hermes_desktop = false;
  openSessionOf(pill(HERMES_ID, "open-d2", "/srv/hermes"));
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), [{ sessionId: "open-d2" }]);
  assert.deepEqual(sent("open_session"), [{ sessionId: "open-d2", path: "/srv/hermes" }]);
});

test("Hermes with no session id still opens the app (the setting decides), with no session", async () => {
  State.settings.hermesApp = "desktop";
  answers.open_hermes_desktop = true;
  openSessionOf({ id: HERMES_ID, name: "Hermes" });
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), [{ sessionId: null }]);
});

test("Hermes in a terminal opens the session's window as any other pill does", async () => {
  noteHermesPlatform("open-c1", "cli");
  State.settings.hermesApp = "desktop";
  openSessionOf(pill(HERMES_ID, "open-c1", "/srv/hermes"));
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), []);
  assert.deepEqual(sent("open_session"), [{ sessionId: "open-c1", path: "/srv/hermes" }]);

  // And with the setting on the terminal, an unknown session goes there too.
  calls.length = 0;
  State.settings.hermesApp = "cli";
  openSessionOf(pill(HERMES_ID, "open-unknown", "/srv/other"));
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), []);
  assert.deepEqual(sent("open_session"), [{ sessionId: "open-unknown", path: "/srv/other" }]);
});

test("another pill is unchanged, whatever the Hermes setting", async () => {
  State.settings.hermesApp = "desktop";
  openSessionOf(pill("integration_claude", "c9", "/srv/proj"));
  openSessionOf(pill("agent_codex", "x9", "/srv/codex"));
  openSessionOf(null);
  await flush();
  assert.deepEqual(sent("open_hermes_desktop"), []);
  assert.deepEqual(sent("open_session"), [
    { sessionId: "c9", path: "/srv/proj" },
    { sessionId: "x9", path: "/srv/codex" },
    { sessionId: null, path: null },
  ]);
});

// ── The finished card ─────────────────────────────────────────────────────────

test("the finished card says Open Hermes for a Hermes session in the app, Open Claude, Open terminal otherwise", () => {
  const actions = new Proxy({}, { get: () => () => {} });
  const finished = buildViews(actions, () => {}).get("finished");
  const label = (task, settings = {}) => {
    State.settings = { ...DEFAULT_SETTINGS, ...settings };
    State.tasks = [{ ...task, state: "finished", steps: [], stepIndex: 0, source: "agent" }];
    State.focusId = task.id;
    finished.sync();
    return finished.el.find("button")[0].textContent;
  };

  noteHermesPlatform("fin-d", "desktop");
  noteHermesPlatform("fin-c", "cli");
  assert.equal(label(pill(HERMES_ID, "fin-d")), "Open Hermes");
  assert.equal(label(pill(HERMES_ID, "fin-c"), { hermesApp: "desktop" }), "Open terminal");
  assert.equal(label(pill(HERMES_ID, "fin-unknown")), "Open terminal");
  assert.equal(label(pill(HERMES_ID, "fin-unknown"), { hermesApp: "desktop" }), "Open Hermes");
  assert.equal(label(pill("agent_claude-desktop")), "Open Claude");
  assert.equal(label(pill("integration_claude"), { hermesApp: "desktop" }), "Open terminal");
});
