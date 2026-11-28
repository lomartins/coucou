// What the island says about a Hermes agent, in words (src/core/hermes-steps.ts):
// the pure part, with no island and no clock of its own.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import {
  COMMENT_MAX,
  MAX_TASK_SESSIONS,
  WORDS_HOLD_MS,
  commentaryLine,
  forgetTasks,
  forgetWords,
  markWords,
  noteTasks,
  parseTodos,
  progressOf,
  readableName,
  setStepClock,
  tasksLine,
  toolWords,
  wordsHold,
} from "../src/core/hermes-steps.ts";

const VERBS = {
  runsCommand: "Runs a command",
  reads: "Reads",
  readsSkill: "Reads a skill",
  writes: "Writes",
  edits: "Edits",
  searches: "Searches",
  searchesWeb: "Searches the web",
  fetches: "Fetches",
  agent: "Agent",
};

const item = (content, status, extra = {}) => ({ id: content, content, status, activeForm: "", ...extra });
const todos = (...pairs) => pairs.map(([content, status], i) => ({ id: String(i + 1), content, status }));

afterEach(() => setStepClock(null));

// ── What the agent says ───────────────────────────────────────────────────────

test("a comment is its first sentence", () => {
  assert.equal(commentaryLine("Let me check the build log first. Then I will fix it."), "Let me check the build log first.");
  assert.equal(commentaryLine("Is it the cache? I think so."), "Is it the cache?");
  assert.equal(commentaryLine("Reading it now"), "Reading it now");
});

test("a comment is cut at its first line when that ends before the sentence does", () => {
  assert.equal(commentaryLine("Checking the files\nand then the config. Done."), "Checking the files");
});

test("a full stop inside a name or after an abbreviation does not end the sentence", () => {
  assert.equal(commentaryLine("Bumping to v1.2.3 and rebuilding. Next."), "Bumping to v1.2.3 and rebuilding.");
  assert.equal(commentaryLine("Looking at e.g. the config file. Next."), "Looking at e.g. the config file.");
});

test("markdown marks are removed and whitespace is collapsed", () => {
  assert.equal(commentaryLine("**Checking** the `build.log`   now."), "Checking the build.log now.");
  assert.equal(commentaryLine("## Plan\nstep"), "Plan");
  assert.equal(commentaryLine("- Run the tests first.\n- Then lint."), "Run the tests first.");
  assert.equal(commentaryLine("```\ncode\n```"), "code");
  assert.equal(commentaryLine("\n\n  spaced \t out  "), "spaced out");
});

test("a long comment is cut with an ellipsis", () => {
  const line = commentaryLine("word ".repeat(60));
  assert.equal([...line].length, COMMENT_MAX);
  assert.ok(line.endsWith("…"));
  assert.equal(commentaryLine("x".repeat(COMMENT_MAX)), "x".repeat(COMMENT_MAX));
});

test("nothing is said for an empty comment", () => {
  for (const empty of ["", "   \n ", "**", "```", "#", undefined, null, 4]) assert.equal(commentaryLine(empty), null, String(empty));
});

// ── The task list ─────────────────────────────────────────────────────────────

test("the item in progress is the one the line is about", () => {
  const items = parseTodos(todos(["Write the plan", "completed"], ["Update the unit tests", "in_progress"], ["Ship it", "pending"]));
  assert.equal(tasksLine("Tasks", progressOf(items)), "Tasks 2/3 · Update the unit tests");
});

test("with nothing in progress it is the first pending item", () => {
  const items = parseTodos(todos(["a", "completed"], ["b", "pending"], ["c", "pending"]));
  assert.equal(tasksLine("Tasks", progressOf(items)), "Tasks 2/3 · b");
  // Several in progress: the first.
  const two = parseTodos(todos(["a", "pending"], ["b", "in_progress"], ["c", "in_progress"]));
  assert.equal(tasksLine("Tasks", progressOf(two)), "Tasks 2/3 · b");
});

test("a finished list is the count alone", () => {
  const items = parseTodos(todos(["a", "completed"], ["b", "completed"], ["c", "cancelled"], ["d", "completed"], ["e", "completed"]));
  assert.equal(tasksLine("Tasks", progressOf(items)), "Tasks 4/4");
});

test("cancelled items are neither counted nor in the position", () => {
  const items = parseTodos(todos(["a", "cancelled"], ["b", "completed"], ["c", "cancelled"], ["d", "in_progress"], ["e", "pending"]));
  assert.equal(tasksLine("Tasks", progressOf(items)), "Tasks 2/3 · d");
  assert.equal(progressOf(parseTodos(todos(["a", "cancelled"]))), null);
  assert.equal(progressOf([]), null);
});

test("the translated label and a long task are cut as said", () => {
  const items = parseTodos(todos(["t".repeat(120), "in_progress"]));
  const line = tasksLine("Tâches", progressOf(items));
  assert.ok(line.startsWith("Tâches 1/1 · "));
  assert.equal([...line.slice("Tâches 1/1 · ".length)].length, 70);
  assert.ok(line.endsWith("…"));
});

test("Claude Code's item in progress reads in its present form", () => {
  const items = parseTodos([
    { content: "Fix the bug", status: "in_progress", activeForm: "Fixing the bug" },
    { content: "Add a test", status: "pending", activeForm: "Adding a test" },
  ]);
  assert.equal(tasksLine("Tasks", progressOf(items)), "Tasks 1/2 · Fixing the bug");
  // A pending item, or one with no present form, reads as its content.
  const none = parseTodos([{ content: "Fix the bug", status: "in_progress" }]);
  assert.equal(tasksLine("Tasks", progressOf(none)), "Tasks 1/1 · Fix the bug");
  const pending = parseTodos([{ content: "Add a test", status: "pending", activeForm: "Adding a test" }]);
  assert.equal(tasksLine("Tasks", progressOf(pending)), "Tasks 1/1 · Add a test");
});

test("what is not a list of tasks is not one", () => {
  for (const odd of [undefined, null, "x", {}, 3]) assert.equal(parseTodos(odd), null);
  assert.deepEqual(parseTodos([1, null, "x"]), []);
  assert.equal(parseTodos(Array.from({ length: 80 }, () => ({ content: "a", status: "pending" }))).length, 40);
});

test("one step per change of the item being worked on", () => {
  const label = "Tasks";
  const first = parseTodos(todos(["a", "in_progress"], ["b", "pending"]));
  assert.equal(noteTasks("s1", first, label), "Tasks 1/2 · a");
  // The same list again, or the same item with another beside it changed: nothing.
  assert.equal(noteTasks("s1", first, label), null);
  assert.equal(noteTasks("s1", parseTodos(todos(["a", "in_progress"], ["b", "pending"], ["c", "pending"])), label), null);
  // The next item.
  assert.equal(noteTasks("s1", parseTodos(todos(["a", "completed"], ["b", "in_progress"])), label), "Tasks 2/2 · b");
  // Everything done, once.
  const done = parseTodos(todos(["a", "completed"], ["b", "completed"]));
  assert.equal(noteTasks("s1", done, label), "Tasks 2/2");
  assert.equal(noteTasks("s1", done, label), null);
  // Another session starts from nothing; so does this one once it is forgotten.
  assert.equal(noteTasks("s2", first, label), "Tasks 1/2 · a");
  forgetTasks("s2");
  assert.equal(noteTasks("s2", first, label), "Tasks 1/2 · a");
  // An empty list says nothing.
  assert.equal(noteTasks("s3", [], label), null);
});

test("only the newest sessions' lists are remembered", () => {
  const list = parseTodos(todos(["a", "in_progress"]));
  for (let i = 0; i <= MAX_TASK_SESSIONS; i++) noteTasks(`many-${i}`, list, "Tasks");
  // The oldest was dropped: it speaks again. The newest is still remembered.
  assert.equal(noteTasks("many-0", list, "Tasks"), "Tasks 1/1 · a");
  assert.equal(noteTasks(`many-${MAX_TASK_SESSIONS}`, list, "Tasks"), null);
});

// ── The tools, in words ───────────────────────────────────────────────────────

const words = (tool, input) => toolWords(tool, input, VERBS);

test("a command is never shown, only that one runs", () => {
  assert.equal(words("terminal", { command: "cd ~/labs/coucou-src && git add -A" }), "Runs a command");
  assert.equal(words("process", { action: "poll", session_id: "secret" }), "Runs a command");
  assert.equal(words("process_manage", { action: "poll" }), "Runs a command");
  assert.equal(words("execute_code", { code: "print(1)" }), "Runs a command");
  assert.equal(words("terminal", undefined), "Runs a command");
});

test("files are shown by their name", () => {
  assert.equal(words("read_file", { path: "/home/me/proj/src/main.rs" }), "Reads · main.rs");
  assert.equal(words("write_file", { path: "C:\\Users\\me\\notes.md", content: "secret" }), "Writes · notes.md");
  assert.equal(words("patch", { path: "src/a.ts", old_string: "x" }), "Edits · a.ts");
  assert.equal(words("read_file", {}), "Reads");
});

test("searches show their pattern or query, cut at 40", () => {
  assert.equal(words("search_files", { pattern: "TODO|FIXME", path: "." }), "Searches · TODO|FIXME");
  assert.equal([...words("search_files", { pattern: "p".repeat(100) }).slice("Searches · ".length)].length, 40);
  assert.equal(words("web_search", { query: "tauri window focus" }), "Searches the web · tauri window focus");
  assert.ok(words("web_search", { query: "q".repeat(100) }).endsWith("…"));
});

test("a fetch shows the host of its first address", () => {
  assert.equal(words("web_extract", { urls: ["https://docs.rs/serde_json/latest/x?y=1", "https://b.dev"] }), "Fetches · docs.rs");
  assert.equal(words("web_extract", { urls: ["example.com/page"] }), "Fetches · example.com");
  assert.equal(words("web_extract", { urls: [] }), "Fetches");
});

test("a delegated task shows its first goal, cut at 60", () => {
  assert.equal(words("delegate_task", { tasks: [{ goal: "Audit the relay" }, { goal: "other" }] }), "Agent · Audit the relay");
  const long = words("delegate_task", { tasks: [{ goal: "g".repeat(100) }] });
  assert.equal([...long.slice("Agent · ".length)].length, 60);
  assert.equal(words("delegate_task", { goal: "Old single goal" }), "Agent · Old single goal");
});

test("a skill is read by its name", () => {
  assert.equal(words("skill_view", { name: "github-pr-workflow" }), "Reads a skill · github-pr-workflow");
});

test("the catalog and the task list add no step of their own", () => {
  for (const tool of ["tool_search", "tool_describe", "todo_list", "TodoWrite"]) assert.equal(words(tool, { query: "x", todos: [] }), null, tool);
  assert.equal(words("tool_call", { calls: [] }), null);
  assert.equal(words("tool_call", {}), null);
  assert.equal(words("tool_call", { calls: [{ name: "tool_search", arguments: {} }] }), null);
});

test("tool_call is described by its first inner call", () => {
  assert.equal(words("tool_call", { calls: [{ name: "terminal", arguments: { command: "ls" } }, { name: "read_file", arguments: {} }] }), "Runs a command");
  assert.equal(words("tool_call", { calls: [{ name: "read_file", arguments: { path: "/a/b/c.txt" } }] }), "Reads · c.txt");
  assert.equal(words("tool_call", { calls: [{ name: "mcp_figma_figma_get_node", arguments: { id: "1" } }] }), "figma get node");
  // A call inside a call is not followed further.
  assert.equal(words("tool_call", { calls: [{ name: "tool_call", arguments: { calls: [{ name: "terminal" }] } }] }), null);
});

test("any other tool reads as its name, with no arguments", () => {
  assert.equal(words("image_generate", { prompt: "a secret" }), "image generate");
  assert.equal(words("text_to_speech", { text: "hello" }), "text to speech");
  assert.equal(words("mcp_github_create_issue", { title: "t" }), "github create issue");
  assert.equal(words("mcp_figma_figma_get_node", {}), "figma get node");
  assert.equal(words("mcp_context_mode_context_mode_ctx_search", {}), "context mode ctx search");
  assert.equal(readableName("mcp_a_a"), "a");
  assert.equal(readableName("connectors__gmail__send"), "connectors gmail send");
  assert.ok([...readableName("x_".repeat(60))].length <= 40);
});

// ── Words hold the line ───────────────────────────────────────────────────────

test("tool steps keep away for 20 seconds after words, by the clock handed in", () => {
  let now = 1_000_000;
  setStepClock(() => now);
  assert.equal(wordsHold("agent_hermes"), false);
  markWords("agent_hermes");
  assert.equal(wordsHold("agent_hermes"), true);
  now += WORDS_HOLD_MS - 1;
  assert.equal(wordsHold("agent_hermes"), true);
  now += 1;
  assert.equal(wordsHold("agent_hermes"), false);
  // Another pill is not held, and a new comment holds again from its own time.
  assert.equal(wordsHold("agent_other"), false);
  markWords("agent_hermes");
  now += 5_000;
  assert.equal(wordsHold("agent_hermes"), true);
  forgetWords("agent_hermes");
  assert.equal(wordsHold("agent_hermes"), false);
});
