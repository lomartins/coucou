// The chat view (src/views/chat.ts) on a fake DOM, through the real bridge:
// the model switcher asks for a provider's models only once it is picked and
// has a key, picking saves the settings, and a streamed answer grows in place.

import { beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { installFakeDom } from "./fakedom.mjs";
import { calls, emit, internals, sent } from "./tauri.mjs";

installFakeDom();
const { buildPrompt } = await import("../src/views/chat.ts");
const { DEFAULT_SETTINGS, State } = await import("../src/core/state.ts");

/** What the mocked Rust side answers, by command. */
let answers;
const plainInvoke = internals.invoke;
internals.invoke = async (cmd, args) => {
  const result = await plainInvoke(cmd, args);
  if (cmd in answers) return typeof answers[cmd] === "function" ? answers[cmd](args) : answers[cmd];
  return result;
};

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

let view;
beforeEach(() => {
  calls.length = 0;
  answers = {};
  State.settings = { ...DEFAULT_SETTINGS, chatModels: {} };
  State.chatHistory = [];
  State.stateOverride = null;
  State.view = "prompt";
  State.droppedFile = null;
  view = buildPrompt(() => {});
  view.sync();
});

const $ = (cls) => view.el.querySelector(cls);
const chips = () => view.el.find(".picker-chip").map((c) => c.textContent);
const models = () => view.el.find(".picker-model").map((m) => m.textContent);

test("the model button shows the active provider's model", () => {
  assert.equal($(".model-name").textContent, "claude-opus-5");
  State.settings = { ...State.settings, chatProvider: "google" };
  view.sync();
  assert.equal($(".model-name").textContent, "gemini-2.0-flash");
  State.settings = { ...State.settings, chatProvider: "ollama" };
  view.sync();
  assert.equal($(".model-name").textContent, "Choose a model");
});

test("a provider without a key is never asked for its models", async () => {
  answers.secret_present = false;
  answers.claude_ready = false;
  $(".model-btn").fire("click");
  await flush();
  assert.ok($(".chat-body").classList.contains("picking"));
  assert.deepEqual(chips(), ["Anthropic", "Google", "OpenAI", "OpenRouter"]);
  assert.equal(sent("claude_ready").length, 1);
  assert.deepEqual(sent("chat_models"), []);
  assert.match($(".picker-status").textContent, /No API key/);
});

test("without a key, Claude Code standing in still lists Claude's models", async () => {
  answers.secret_present = false;
  answers.claude_ready = true;
  answers.chat_models = [{ id: "claude-opus-5", label: "Claude Opus 5" }];
  $(".model-btn").fire("click");
  await flush();
  assert.deepEqual(sent("secret_present"), []);
  assert.deepEqual(sent("chat_models"), [{ provider: "anthropic" }]);
  assert.deepEqual(models(), ["Claude Opus 5"]);
});

test("with a key, the models are listed and picking one saves it", async () => {
  answers.secret_present = true;
  answers.claude_ready = true;
  answers.chat_models = [
    { id: "claude-opus-5", label: "Claude Opus 5" },
    { id: "claude-sonnet-5", label: "Claude Sonnet 5" },
  ];
  $(".model-btn").fire("click");
  await flush();
  assert.deepEqual(sent("chat_models"), [{ provider: "anthropic" }]);
  assert.deepEqual(models(), ["Claude Opus 5", "Claude Sonnet 5"]);
  view.el.find(".picker-model")[1].fire("click");
  assert.equal(State.settings.model, "claude-sonnet-5");
  assert.equal(sent("save_settings").at(-1).settings.model, "claude-sonnet-5");
  assert.ok(!$(".chat-body").classList.contains("picking"));
  assert.equal($(".model-name").textContent, "claude-sonnet-5");
});

test("switching provider saves it and asks the new provider only", async () => {
  answers.secret_present = (args) => args.key === "google-api-key";
  answers.chat_models = (args) => (args.provider === "google" ? [{ id: "gemini-2.5-flash", label: "gemini-2.5-flash" }] : []);
  $(".model-btn").fire("click");
  await flush();
  assert.deepEqual(sent("chat_models"), []);
  view.el.find(".picker-chip")[1].fire("click");
  await flush();
  assert.equal(State.settings.chatProvider, "google");
  assert.deepEqual(sent("chat_models"), [{ provider: "google" }]);
  // The saved model was not offered: the flash one is kept instead, and saved.
  assert.equal(State.settings.chatModels.google, "gemini-2.5-flash");
  assert.equal(sent("save_settings").at(-1).settings.chatModels.google, "gemini-2.5-flash");
  assert.deepEqual(models(), ["gemini-2.5-flash"]);
});

test("a local answer streams into one reply, then the finished text replaces it", async () => {
  let finish;
  answers.chat_send = () => new Promise((resolve) => (finish = resolve));
  const input = $(".chat-input");
  input.value = "hello";
  $(".send-btn").fire("click");
  await flush();
  view.sync(); // what State.notify() does in the island
  assert.ok($(".model-btn").disabled, "no switching mid-answer");
  assert.ok($(".typing"), "dots until the first visible text");

  emit("chat-delta", ""); // still thinking
  assert.ok($(".typing"));
  emit("chat-delta", "Hel");
  emit("chat-delta", "Hello **there**");
  view.sync(); // another view update mid-stream must not wipe the live answer
  assert.equal($(".typing"), null);
  const replies = view.el.find(".reply");
  assert.equal(replies.length, 1);
  assert.equal(replies[0].find("STRONG")[0].textContent, "there");

  finish({ text: "Hello **there**!" });
  await flush();
  view.sync();
  assert.equal(view.el.find(".reply").length, 1);
  assert.equal(view.el.find(".reply")[0].textContent, "Hello there!");
  assert.deepEqual(State.chatHistory.map((m) => m.role), ["user", "assistant"]);
  assert.ok(!$(".model-btn").disabled);
});

test("once the answer is in, the field takes the focus back, enabled", async () => {
  let finish;
  answers.chat_send = () => new Promise((resolve) => (finish = resolve));
  const input = $(".chat-input");
  const focused = [];
  input.focus = () => focused.push(input.disabled ? "disabled" : "enabled");
  input.value = "hello";
  $(".send-btn").fire("click");
  await flush();
  view.sync(); // mid-answer: the field is disabled
  assert.ok(input.disabled);

  finish({ text: "Hi!" });
  await flush(); // no sync yet: in the island it runs on the next frame
  assert.equal(input.disabled, false);
  assert.deepEqual(focused, ["enabled"]);
});

test("a failed answer leaves the chat for the note without taking the focus", async () => {
  answers.chat_send = () => Promise.reject(new Error("no key"));
  const input = $(".chat-input");
  const focused = [];
  input.focus = () => focused.push(true);
  input.value = "hello";
  $(".send-btn").fire("click");
  await flush();
  await flush();
  assert.equal(State.view, "note");
  assert.deepEqual(focused, []);
});

// ── Hermes, and a picker with room for its list ───────────────────────────────

const subRow = (provider, tool, on = true) => ({
  provider, tool, on, installed: true, signIn: "x", installUrl: "https://x", subscriptionOnly: false,
});

/** Fires `type` on `el` with the properties a real event carries. */
function fireWith(el, type, props = {}) {
  const event = {
    type, defaultPrevented: false, stopped: false, ...props,
    preventDefault() { this.defaultPrevented = true; },
    stopPropagation() { this.stopped = true; },
  };
  for (const fn of el.listeners.get(type) ?? []) fn(event);
  return event;
}

const HERMES_MODELS = [
  { id: "anthropic:claude-opus-5-5", label: "Claude Opus 5.5" },
  { id: "anthropic:claude-haiku-5-5", label: "Claude Haiku 5.5" },
  { id: "opencode-go:muse-spark-1.3-contributor", label: "Muse Spark 1.3 (OpenCode Go)" },
];

test("through Hermes the picker lists its models, marks the saved one and saves a pick", async () => {
  State.settings = { ...State.settings, chatProvider: "hermes" };
  answers.subscription_status = [subRow("hermes", "Hermes")];
  answers.chat_models = HERMES_MODELS;
  view.sync();
  $(".model-btn").fire("click");
  await flush();
  assert.deepEqual(sent("chat_models"), [{ provider: "hermes" }]);
  assert.deepEqual(models(), HERMES_MODELS.map((m) => m.label));
  // Nothing saved yet: the first one is the default, and it is the one marked.
  assert.deepEqual(view.el.find(".picker-model").map((m) => m.classList.contains("on")), [true, false, false]);
  assert.ok(chips().includes("Hermes"));

  view.el.find(".picker-model")[2].fire("click");
  assert.equal(State.settings.chatModels.hermes, "opencode-go:muse-spark-1.3-contributor");
  assert.equal(sent("save_settings").at(-1).settings.chatModels.hermes, "opencode-go:muse-spark-1.3-contributor");
  assert.equal(State.settings.model, "claude-opus-5", "Claude's own setting is left alone");
  assert.equal($(".model-name").textContent, "muse-spark-1.3-contributor · Hermes");
});

test("a saved Hermes model that is no longer offered gives way to the default one", async () => {
  State.settings = { ...State.settings, chatProvider: "hermes", chatModels: { hermes: "gone:model" } };
  answers.subscription_status = [subRow("hermes", "Hermes")];
  answers.chat_models = HERMES_MODELS;
  view.sync();
  $(".model-btn").fire("click");
  await flush();
  assert.equal(State.settings.chatModels.hermes, "anthropic:claude-opus-5-5");
});

test("a tool that keeps its own model still hides the choice", async () => {
  State.settings = { ...State.settings, chatProvider: "google" };
  answers.subscription_status = [subRow("google", "Antigravity CLI")];
  answers.chat_models = [{ id: "", label: "The model chosen in Antigravity CLI" }];
  view.sync();
  $(".model-btn").fire("click");
  await flush();
  assert.equal(State.settings.chatModels.google, undefined);
  // The one row, "the model chosen in the tool", is the marked one.
  assert.deepEqual(view.el.find(".picker-model").map((m) => m.classList.contains("on")), [true]);
});

test("the open picker has its own close button and Escape, and gives the focus back", async () => {
  answers.secret_present = true;
  answers.chat_models = [{ id: "claude-opus-5", label: "Claude Opus 5" }];
  const input = $(".chat-input");
  const focused = [];
  input.focus = () => focused.push("input");
  $(".model-btn").fire("click");
  await flush();
  assert.ok($(".chat-body").classList.contains("picking"));

  // Escape inside the picker closes it, and is not heard by the island (which would fold away).
  const escape = fireWith($(".picker"), "keydown", { key: "Escape" });
  assert.ok(escape.stopped && escape.defaultPrevented);
  assert.ok(!$(".chat-body").classList.contains("picking"));
  assert.deepEqual(focused, ["input"]);

  // Another key does nothing; the close button does the same as Escape.
  $(".model-btn").fire("click");
  await flush();
  const other = fireWith($(".picker"), "keydown", { key: "a" });
  assert.ok(!other.stopped);
  assert.ok($(".chat-body").classList.contains("picking"));
  $(".picker-close").fire("click");
  assert.ok(!$(".chat-body").classList.contains("picking"));
});

test("the provider chips are one scrolling row beside the close button", async () => {
  answers.secret_present = true;
  answers.chat_models = [];
  $(".model-btn").fire("click");
  await flush();
  const head = $(".picker-head");
  assert.deepEqual(head.children.map((c) => c.className), ["picker-chips", "picker-close"]);
  assert.ok(head.children[0].find(".picker-chip").length >= 4);
});

test("the wheel scrolls the model list, and the chips sideways", async () => {
  answers.secret_present = true;
  answers.chat_models = Array.from({ length: 12 }, (_, i) => ({ id: `m${i}`, label: `Model ${i}` }));
  $(".model-btn").fire("click");
  await flush();
  const list = $(".picker-list");
  // Room to scroll: the wheel moves the list and the page is not scrolled with it.
  Object.assign(list, { scrollHeight: 400, clientHeight: 150, scrollTop: 0 });
  const turn = fireWith(list, "wheel", { deltaY: 40, deltaX: 0, deltaMode: 0 });
  assert.equal(list.scrollTop, 40);
  assert.ok(turn.defaultPrevented);
  fireWith(list, "wheel", { deltaY: 3, deltaX: 0, deltaMode: 1 }); // three lines
  assert.equal(list.scrollTop, 40 + 48);
  fireWith(list, "wheel", { deltaY: -500, deltaX: 0, deltaMode: 0 });
  assert.ok(list.scrollTop <= 0 || list.scrollTop === 40 + 48 - 500);
  // Nothing to scroll, or a zoom gesture: the wheel is left alone.
  Object.assign(list, { scrollHeight: 100, clientHeight: 150, scrollTop: 0 });
  assert.ok(!fireWith(list, "wheel", { deltaY: 40, deltaX: 0, deltaMode: 0 }).defaultPrevented);
  Object.assign(list, { scrollHeight: 400 });
  assert.ok(!fireWith(list, "wheel", { deltaY: 40, deltaX: 0, deltaMode: 0, ctrlKey: true }).defaultPrevented);

  const row = $(".picker-chips");
  Object.assign(row, { scrollWidth: 900, clientWidth: 300, scrollLeft: 0 });
  assert.ok(fireWith(row, "wheel", { deltaY: 30, deltaX: 0, deltaMode: 0 }).defaultPrevented);
  assert.equal(row.scrollLeft, 30);
  fireWith(row, "wheel", { deltaY: 0, deltaX: 20, deltaMode: 0 });
  assert.equal(row.scrollLeft, 50);
});
