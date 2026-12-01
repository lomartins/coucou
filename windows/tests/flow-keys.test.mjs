// The dictation key: the left keys and a shortcut of one's own (src/hub/keys.ts,
// keyLabel in src/hub/ui.ts, flowKeyId in src/core/flow.ts).

import { test } from "node:test";
import assert from "node:assert/strict";
import { comboFromKeys, comboProblem, comboWarnings, keyErrorText, knownCode, problemText } from "../src/hub/keys.ts";
import { keyLabel } from "../src/hub/ui.ts";
import { flowKeyId } from "../src/core/flow.ts";
import { setLanguage } from "../src/i18n/i18n.ts";

test("the keys held become a shortcut: modifiers first, known keys only, four at most", () => {
  assert.deepEqual(comboFromKeys(["KeyF", "ShiftLeft", "AltLeft"]), ["AltLeft", "ShiftLeft", "KeyF"]);
  assert.deepEqual(comboFromKeys(["ControlLeft"]), ["ControlLeft"]);
  assert.deepEqual(comboFromKeys(["Numpad5", "KeyQ"]), ["KeyQ"]);
  assert.deepEqual(comboFromKeys(["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft", "KeyF"]), ["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft"]);
  assert.equal(knownCode("F13"), true);
  assert.equal(knownCode("F25"), false);
  assert.equal(knownCode("Enter"), false);
});

test("a key is written the way it is printed", () => {
  setLanguage("en");
  assert.equal(keyLabel("left_alt"), "Left Alt");
  assert.equal(keyLabel("custom:AltLeft+ShiftLeft+KeyF"), "Alt + Shift + F");
  assert.equal(keyLabel("custom:ControlLeft+MetaLeft", "linux"), "Ctrl + Super");
  assert.equal(keyLabel("custom:AltRight"), "Right Alt");
  assert.equal(keyLabel("custom:F9"), "F9");
  assert.equal(keyLabel("custom:"), "Right Ctrl");
  assert.equal(flowKeyId({ key: "custom", keyCombo: ["AltLeft", "KeyF"] }), "custom:AltLeft+KeyF");
  assert.equal(flowKeyId({ key: "left_shift", keyCombo: [] }), "left_shift");
  setLanguage("fr");
  assert.equal(keyLabel("left_ctrl"), "Ctrl de gauche");
});

test("a recorded shortcut is refused with the reason, not changed", () => {
  assert.deepEqual(comboProblem([], undefined), { kind: "empty" });
  assert.deepEqual(comboProblem(["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft", "KeyF"], undefined), { kind: "too_long" });
  assert.deepEqual(comboProblem(["ControlLeft", "Numpad5"], undefined), { kind: "unknown", code: "Numpad5" });
  // A key that is not a modifier needs one; modifiers alone and with a key are fine.
  assert.deepEqual(comboProblem(["KeyF"], undefined), { kind: "no_modifier" });
  assert.deepEqual(comboProblem(["F9", "Space"], undefined), { kind: "no_modifier" });
  assert.equal(comboProblem(["AltRight"], undefined), null);
  assert.equal(comboProblem(["AltLeft", "ShiftLeft", "KeyF"], undefined), null);
  assert.deepEqual(comboProblem(["ControlLeft", "AltLeft", "Delete"], undefined), { kind: "ctrl_alt_del" });
});

test("the keys of one of Coucou's own shortcuts are not kept for dictation", () => {
  // Ctrl+Alt+Space opens the chat: holding Ctrl and Alt with Space would do both.
  const c = comboProblem(["ControlLeft", "AltLeft", "Space"], undefined);
  assert.equal(c.kind, "conflict");
  assert.equal(c.id, "openChat");
  assert.equal(comboProblem(["ControlRight", "AltRight", "Space"], undefined).kind, "conflict");
  // Extra modifiers still hold the shortcut's keys.
  assert.equal(comboProblem(["ControlLeft", "AltLeft", "ShiftLeft", "KeyA"], undefined).kind, "conflict");
  // Another key, or a modifier missing, is no conflict.
  assert.equal(comboProblem(["ControlLeft", "ShiftLeft", "Space"], undefined), null);
  assert.equal(comboProblem(["AltLeft", "KeyA"], undefined), null);
  // The user's own binding counts, a turned-off one does not; Ctrl+Alt+N is off by default.
  assert.equal(comboProblem(["ControlLeft", "AltLeft", "KeyN"], undefined), null);
  assert.equal(comboProblem(["ControlLeft", "AltLeft", "KeyN"], { toggleIsland: { keys: "Ctrl+Alt+N", enabled: true } }).kind, "conflict");
  assert.equal(comboProblem(["ControlLeft", "AltLeft", "KeyA"], { goToAlert: { keys: "Ctrl+Alt+A", enabled: false } }), null);
  assert.equal(comboProblem(["ControlLeft", "ShiftLeft", "KeyK"], { openChat: { keys: "Ctrl+Shift+K", enabled: true } }).kind, "conflict");
});

test("AltGr and the Windows key are warned about, not refused", () => {
  assert.deepEqual(comboWarnings(["AltRight"], "linux"), ["altgr"]);
  assert.deepEqual(comboWarnings(["ControlLeft", "AltLeft", "KeyF"], "windows"), ["altgr"]);
  assert.deepEqual(comboWarnings(["ControlLeft", "AltLeft", "KeyF"], "linux"), []);
  assert.deepEqual(comboWarnings(["ControlLeft", "MetaLeft"], "windows"), ["win"]);
  assert.deepEqual(comboWarnings(["AltLeft", "ShiftLeft", "KeyF"], "windows"), []);
});

test("the reasons Rust gives are written in the user's language", () => {
  setLanguage("en");
  assert.equal(keyErrorText("empty", "windows"), "The shortcut has no keys. Record it again.");
  assert.equal(keyErrorText("unknown:Hyper", "linux"), "Coucou doesn't know the key Hyper.");
  assert.equal(keyErrorText("too_long", "linux"), "A shortcut holds at most 4 keys.");
  assert.equal(keyErrorText("back:listen:hook failed", "windows"), "The system refused to watch that shortcut. Coucou went back to Right Ctrl.");
  assert.equal(problemText({ kind: "conflict", id: "openChat", keys: "Ctrl+Alt+Space" }, "windows"), "Ctrl+Alt+Space is already Coucou's shortcut to: Open the chat. Pick other keys.");
  setLanguage("pt-BR");
  assert.equal(keyErrorText("empty", "windows"), "O atalho não tem teclas. Grave de novo.");
  assert.match(keyErrorText("back:empty", "windows"), /^O atalho não tem teclas\. Grave de novo\. O Coucou voltou para .+\.$/);
  setLanguage("en");
});
