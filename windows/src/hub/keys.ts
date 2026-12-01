// The keys a shortcut of one's own may hold, by their KeyboardEvent.code name:
// the same list as the Rust side's (src-tauri/src/flow/logic.rs, known_code).

import { t } from "../i18n/i18n";
import { activeKeys, displayKeys, parseKeys, SHORTCUT_TEXT, type Bindings, type ShortcutId } from "../core/shortcuts";

export const MAX_COMBO = 4;

const MODIFIERS = ["ControlLeft", "ControlRight", "AltLeft", "AltRight", "ShiftLeft", "ShiftRight", "MetaLeft", "MetaRight"];
const OTHERS = ["Space", "Backquote", "Insert", "Pause", "ScrollLock", "CapsLock", "ContextMenu"];

export function knownCode(code: string): boolean {
  return MODIFIERS.includes(code) || OTHERS.includes(code) ||
    /^Key[A-Z]$/.test(code) || /^Digit[0-9]$/.test(code) || /^F([1-9]|1[0-9]|2[0-4])$/.test(code);
}

/**
 * The keys held together → the shortcut: the known ones, modifiers first
 * (Ctrl, Alt, Shift, Win), then the others in the order pressed; at most four.
 */
export function comboFromKeys(held: string[]): string[] {
  const known = [...new Set(held.filter(knownCode))];
  const mods = MODIFIERS.filter((m) => known.includes(m));
  const rest = known.filter((k) => !MODIFIERS.includes(k));
  return [...mods, ...rest].slice(0, MAX_COMBO);
}

// ── Checks before a shortcut is kept ──────────────────────────────────────────
// The Rust side refuses the same things (flow/logic.rs, KeyProblem) and says why
// with a code; the texts are written here, in the user's language.

/** Why a recorded shortcut can't be kept: `code` is the Rust reason, plus the page's own checks. */
export type ComboProblem =
  | { kind: "empty" }
  | { kind: "too_long" }
  | { kind: "unknown"; code: string }
  | { kind: "no_modifier" }
  | { kind: "ctrl_alt_del" }
  /** One of Coucou's own global shortcuts (src/core/shortcuts.ts, shortcuts.rs) is held by it. */
  | { kind: "conflict"; id: ShortcutId; keys: string };

export type ComboWarning = "altgr" | "win";

const isMod = (code: string) => MODIFIERS.includes(code);
const hasMod = (codes: string[], name: "Control" | "Alt" | "Shift" | "Meta") => codes.some((c) => c === `${name}Left` || c === `${name}Right`);

/** The key of a recorded code the way an accelerator spells it ("KeyF" → "F"). */
function acceleratorKey(code: string): string {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  return code;
}

/**
 * What stops the keys held in the recorder from being a dictation shortcut, or
 * null. `held` is what was pressed, unfiltered (an unknown key is named, not
 * dropped); `stored` is settings.shortcuts, to find a Coucou shortcut the keys
 * would also trigger: its modifiers and its key are all in the held keys.
 */
export function comboProblem(held: string[], stored: Bindings | undefined): ComboProblem | null {
  const codes = [...new Set(held)];
  if (codes.length === 0) return { kind: "empty" };
  // Windows keeps Ctrl+Alt+Del for itself: no program sees it.
  if (codes.includes("Delete") && hasMod(codes, "Control") && hasMod(codes, "Alt")) return { kind: "ctrl_alt_del" };
  const unknown = codes.find((c) => !knownCode(c));
  if (unknown) return { kind: "unknown", code: unknown };
  if (codes.length > MAX_COMBO) return { kind: "too_long" };
  const others = codes.filter((c) => !isMod(c));
  if (others.length > 0 && codes.every((c) => !isMod(c))) return { kind: "no_modifier" };
  if (others.length > 0) {
    const mains = others.map(acceleratorKey);
    for (const [id, keys] of activeKeys(stored)) {
      const c = parseKeys(keys);
      if (!c) continue;
      const modsInside = (!c.ctrl || hasMod(codes, "Control")) && (!c.alt || hasMod(codes, "Alt")) &&
        (!c.shift || hasMod(codes, "Shift")) && (!c.meta || hasMod(codes, "Meta"));
      if (modsInside && mains.includes(c.key)) return { kind: "conflict", id: id as ShortcutId, keys };
    }
  }
  return null;
}

/** What is worth saying about a shortcut that can be kept: AltGr and the Windows key. */
export function comboWarnings(combo: string[], platform: "windows" | "linux"): ComboWarning[] {
  const out: ComboWarning[] = [];
  // The right Alt is AltGr on many keyboards; on Windows, Ctrl+Alt is AltGr too.
  if (combo.includes("AltRight") || (platform === "windows" && hasMod(combo, "Control") && hasMod(combo, "Alt"))) out.push("altgr");
  if (hasMod(combo, "Meta")) out.push("win");
  return out;
}

export function problemText(p: ComboProblem, platform: "windows" | "linux"): string {
  switch (p.kind) {
    case "empty":
      return t("The shortcut has no keys. Record it again.");
    case "too_long":
      return t("A shortcut holds at most {0} keys.", { 0: MAX_COMBO });
    case "unknown":
      return t("Coucou doesn't know the key {0}.", { 0: p.code });
    case "no_modifier":
      return t("Hold Ctrl, Alt, Shift or {0} with it: a key alone would fire while you type.", { 0: platform === "windows" ? "Win" : "Super" });
    case "ctrl_alt_del":
      return t("Ctrl+Alt+Del belongs to Windows: Coucou never sees it. Pick other keys.");
    case "conflict":
      return t("{0} is already Coucou's shortcut to: {1}. Pick other keys.", { 0: displayKeys(p.keys), 1: t(SHORTCUT_TEXT[p.id]) });
  }
}

export function warningText(w: ComboWarning, platform: "windows" | "linux"): string {
  return w === "altgr"
    ? t("AltGr types characters on many keyboards: this shortcut may get in the way of typing.")
    : t("The desktop keeps many shortcuts with {0} for itself: this one may not work.", { 0: platform === "windows" ? "Win" : "Super" });
}

/**
 * The reason the dictation key failed, as Rust says it (`flow-key-error`,
 * `FlowStatus.keyError`, flow_set_prefs's refusal): "empty", "too_long",
 * "unknown:Hyper", "no_modifier", "listen:…", and "back:…" when Coucou went
 * back to Right Ctrl.
 */
export function keyErrorText(code: string, platform: "windows" | "linux"): string {
  const back = code.startsWith("back:");
  const reason = back ? code.slice(5) : code;
  let text: string;
  if (reason === "empty") text = problemText({ kind: "empty" }, platform);
  else if (reason === "too_long") text = problemText({ kind: "too_long" }, platform);
  else if (reason === "no_modifier") text = problemText({ kind: "no_modifier" }, platform);
  else if (reason.startsWith("unknown:")) text = problemText({ kind: "unknown", code: reason.slice(8) }, platform);
  else text = t("The system refused to watch that shortcut.");
  return back ? `${text} ${t("Coucou went back to {0}.", { 0: t("Right {0}", { 0: "Ctrl" }) })}` : text;
}
