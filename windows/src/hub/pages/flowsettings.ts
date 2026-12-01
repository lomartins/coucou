// Flow → Settings: the key, where the pill is, the microphone, the voice
// model, the Notetaker's summaries, the window and the history. Port of
// FlowHubSettings.swift.

import { h, clear } from "../../views/dom";
import { t } from "../../i18n/i18n";
import { Bridge, onEvent } from "../../core/bridge";
import type { Bindings } from "../../core/shortcuts";
import {
  DIARIZE_SPEAKERS_MAX, FlowBridge, flowKeyId, sensitivityFromThreshold, thresholdFromSensitivity,
  type Edge, type EmbeddingId, type FlowKey, type ModelInfo, type ModelsStatus,
} from "../../core/flow";
import { comboFromKeys, comboProblem, comboWarnings, keyErrorText, problemText, warningText } from "../keys";
import type { HubContext, PageId } from "../shell";
import { pageSave } from "../save";
import { anchor, button, card, divider, keyKeycap, keycap, keyLabel, label, number, row, segmented, select, toggle } from "../ui";

/** Download / progress / installed, for the voice model. Redraws itself. */
export function modelsControl(ctx: HubContext, onReady?: () => void): HTMLElement {
  const el = h("div", { style: "display:flex;align-items:center;gap:8px" });
  let confirming = false;
  const draw = (models: ModelsStatus) => {
    clear(el);
    const m = models.parakeet;
    if (m.state === "missing") {
      el.append(button(t("Download"), () => void FlowBridge.download(), "primary"));
    } else if (m.state === "downloading") {
      const bar = h("div", { class: "hub-progress" }, h("i", { style: `width:${Math.round(m.fraction * 100)}%` }));
      el.append(bar, h("span", { class: "hub-note", text: `${Math.round(m.fraction * 100)} %` }));
    } else if (m.state === "failed") {
      el.append(h("span", { class: "hub-note", text: m.error, title: m.error, style: "max-width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" }));
      el.append(button(t("Retry"), () => void FlowBridge.download()));
    } else if (confirming) {
      el.append(
        button(t("Remove the models"), () => {
          confirming = false;
          void FlowBridge.removeModels();
        }, "danger", true),
        button(t("Cancel"), () => {
          confirming = false;
          draw(ctx.status.models);
        }, "", true),
      );
    } else {
      const ok = h("button", { class: "hub-link", style: "color:var(--hub-green)", text: `✓ ${t("Installed")}`, title: t("Remove the models") });
      ok.addEventListener("click", () => {
        confirming = true;
        draw(ctx.status.models);
      });
      el.append(ok);
    }
  };
  draw(ctx.status.models);
  void onEvent<ModelsStatus>("speech-models", (models) => {
    if (!el.isConnected) return;
    const wasReady = ctx.status.models.parakeet.state === "ready";
    ctx.status.models = models;
    draw(models);
    if (!wasReady && models.parakeet.state === "ready") onReady?.();
  });
  return el;
}

/** "ab12cd34ef56…": the start of a hash, enough to compare; the whole one is the tooltip. */
const shortSha = (sha: string) => sha.slice(0, 12);
const megabytes = (bytes: number) => `${number(bytes / 1_000_000, 1)} MB`;

/** What a file does, in words. The models' own names are not translated. */
function roleLabel(role: string): string {
  if (role === "segmentation") return t("Segmentation model");
  if (role === "embedding") return t("Voice embedding model");
  return t("Recognition");
}

function stateLabel(set: ModelInfo): string {
  const s = set.state;
  if (s.state === "downloading") return `${Math.round(s.fraction * 100)} %`;
  if (s.state === "ready") return `✓ ${t("Ready")}`;
  if (s.state === "failed") return t("Failed");
  if (s.state === "corrupt") return t("Corrupt");
  return t("Missing");
}

/**
 * Speaker separation: how many people, how sensitive, which voice model, and
 * what is in use now. The choices are kept as they are moved.
 */
export function speakerSeparation(ctx: HubContext, page: PageId): HTMLElement {
  const prefs = ctx.status.prefs;
  const embeddings = ctx.status.models.embeddings ?? [];
  const people: [string, string][] = [["-1", t("Automatic")]];
  for (let n = 1; n <= DIARIZE_SPEAKERS_MAX; n++) people.push([String(n), String(n)]);

  const sensitivity = sensitivityFromThreshold(prefs.diarizeThreshold);
  const slider = h("input", { type: "range", min: "0", max: "100", step: "1", value: String(sensitivity), style: "width:140px" }) as HTMLInputElement;
  const value = h("span", { class: "hub-note", style: "min-width:84px;text-align:end" });
  const inUse = h("div", { class: "hub-note" });
  const draw = () => {
    const p = ctx.status.prefs;
    const named = embeddings.find((e) => e.id === p.diarizeEmbedding)?.name ?? p.diarizeEmbedding;
    value.textContent = `${sensitivityFromThreshold(p.diarizeThreshold)} % · ${number(p.diarizeThreshold, 2)}`;
    inUse.textContent = `${t("In use")}: ${t("Number of people")} ${p.diarizeSpeakers > 0 ? p.diarizeSpeakers : t("Automatic")} · ${t("Voice sensitivity")} ${value.textContent} · ${named}`;
  };
  // Saves when the slider is let go; the number follows it while it moves.
  slider.addEventListener("input", () => {
    ctx.status.prefs.diarizeThreshold = thresholdFromSensitivity(Number(slider.value));
    draw();
  });
  slider.addEventListener("change", () => void ctx.setPrefs((p) => (p.diarizeThreshold = thresholdFromSensitivity(Number(slider.value)))));
  draw();

  const choices: [EmbeddingId, string][] = embeddings.map((e) => [e.id, e.name]);
  const embeddingRow = choices.length
    ? [
        divider(),
        row(t("Voice embedding model"), t("Downloaded when you pick it; until then, the default model is used."),
          select(choices, prefs.diarizeEmbedding, (id) => {
            const picked = embeddings.find((e) => e.id === id);
            // Each model has its own sensible threshold: the slider goes to it.
            void ctx.setPrefs((p) => {
              p.diarizeEmbedding = id;
              if (picked) p.diarizeThreshold = picked.defaultThreshold;
            }).then(() => {
              if (picked && !picked.present) void FlowBridge.download();
              ctx.navigate(page);
            });
          })),
      ]
    : [];
  return card(
    row(t("Number of people"), t("In a call, the others; with people around one computer, everyone."),
      select(people, String(prefs.diarizeSpeakers), (v) => void ctx.setPrefs((p) => (p.diarizeSpeakers = Number(v))).then(draw))),
    divider(),
    row(t("Voice sensitivity"), t("Higher: voices are told apart more easily, but one person may be split in two."), slider, value),
    ...embeddingRow,
    inUse,
  );
}

/** The model files: what each set is, its revision, every file with its short SHA-256, size and state. */
export function modelsCard(ctx: HubContext): HTMLElement {
  const el = card();
  const verifying = new Set<string>();
  const draw = () => {
    clear(el);
    const sets = ctx.status.models.sets ?? [];
    for (const [i, set] of sets.entries()) {
      if (i > 0) el.append(divider());
      const busy = verifying.has(set.id);
      const actions: HTMLElement[] = [h("span", { class: "hub-note", text: stateLabel(set) })];
      if (set.state.state === "corrupt") actions.push(button(t("Download"), () => void FlowBridge.download(), "primary", true));
      actions.push(button(busy ? t("Verifying…") : t("Verify"), () => {
        if (verifying.has(set.id)) return;
        verifying.add(set.id);
        draw();
        void FlowBridge.verifyModels(set.id).then((models) => {
          if (models) ctx.status.models = models;
        }).finally(() => {
          verifying.delete(set.id);
          if (el.isConnected) draw();
        });
      }, "", true));
      el.append(row(set.name, `${set.version} · ${set.revision} · ${megabytes(set.totalSize)}`, ...actions));
      for (const f of set.files) {
        const bad = set.state.state === "corrupt" && set.state.files.includes(f.name);
        const line = row(
          f.label,
          `${roleLabel(f.role)} · ${f.name} · ${megabytes(f.size)}`,
          h("span", { class: "hub-note", title: f.sha256, style: bad ? "color:var(--hub-red,#f87171)" : "", text: `${f.present ? (bad ? "✗" : f.verified ? "✓" : "·") : "–"} ${shortSha(f.sha256)}` }),
        );
        line.title = f.path;
        el.append(line);
      }
    }
  };
  draw();
  void onEvent<ModelsStatus>("speech-models", (models) => {
    if (!el.isConnected) return;
    ctx.status.models = models;
    draw();
  });
  return el;
}

export async function flowSettingsPage(page: HTMLElement, ctx: HubContext) {
  const status = await ctx.refresh();
  const prefs = status.prefs;
  page.append(ctx.hero("flowsettings", t("Settings"), null));

  // ── Keys ──
  const keys: [FlowKey, string][] = [
    ["right_ctrl", t("Right {0}", { 0: "Ctrl" })],
    ["right_alt", t("Right {0}", { 0: "Alt" })],
    ["right_shift", t("Right {0}", { 0: "Shift" })],
    ["left_ctrl", t("Left {0}", { 0: "Ctrl" })],
    ["left_alt", t("Left {0}", { 0: "Alt" })],
    ["left_shift", t("Left {0}", { 0: "Shift" })],
    ["left_ctrl_super", status.platform === "windows" ? "Ctrl + Win" : "Ctrl + Super"],
    ["custom", t("A shortcut of your own…")],
  ];
  // A shortcut of one's own: its keys, and the button that records new ones.
  // Coucou's own global shortcuts, to tell when the keys recorded would also fire one.
  const stored: Bindings | undefined = prefs.key === "custom" ? (await Bridge.boot())?.settings.shortcuts : undefined;
  const recordRow = prefs.key === "custom" && status.keys !== "wayland"
    ? [divider(), row(t("Your shortcut"), t("Hold the keys together to dictate. Its letter no longer reaches the app in front while you hold them."),
      shortcutRecorder(prefs.keyCombo, status.platform, stored, (combo) => void ctx.setPrefs((p) => {
        p.key = "custom";
        p.keyCombo = combo;
      }).then(() => ctx.navigate("flowsettings"))))]
    : [];
  const edges: [Edge, string][] = [["bottom", t("Bottom")], ["bottom-left", t("Bottom-left")], ["bottom-right", t("Bottom-right")], ["left", t("Left")], ["right", t("Right")]];
  page.append(label(t("Keys")));
  const keysCard = card(
    row(t("Hold a key to dictate anywhere"), null, toggle(prefs.enabled, (on) => void ctx.setPrefs((p) => (p.enabled = on)))),
    divider(),
    status.keys === "wayland"
      ? row(t("Hold to dictate"), null, keyKeycap("wayland", status.platform))
      : row(t("Hold to dictate"), prefs.key === "right_alt" ? t("On a keyboard with AltGr, the right Alt types characters: pick another key.") : null,
        select(keys, prefs.key, (key) => void ctx.setPrefs((p) => (p.key = key)).then(() => ctx.navigate("flowsettings")))),
    ...recordRow,
    divider(),
    row(t("Where the pill is"), null, segmented(edges, prefs.edge, (edge) => void ctx.setPrefs((p) => (p.edge = edge)))),
    divider(),
    row(
      t("Hide the pill until I dictate"),
      t("It shows only while you dictate, record a call or get a message. The dictation key still works."),
      toggle(prefs.hidePill, (on) => void ctx.setPrefs((p) => (p.hidePill = on))),
    ),
    divider(),
    row(t("Hands-free"),
      prefs.oneTapHandsFree ? t("Tap once, speak as long as you like, tap again to paste.") : t("Tap twice, speak as long as you like, tap once to paste."),
      keyKeycap(status.keys === "wayland" ? "wayland" : flowKeyId(prefs), status.platform, !prefs.oneTapHandsFree)),
    divider(),
    row(t("Hands-free with one press"), null, toggle(prefs.oneTapHandsFree, (on) => void ctx.setPrefs((p) => (p.oneTapHandsFree = on)).then(() => ctx.navigate("flowsettings")))),
    divider(),
    row(t("Paste the last dictation again"), t("When the words went to the wrong place."), button(t("Paste again"), () => void FlowBridge.pasteAgain(), "", true)),
    divider(),
    row(t("Cancel a dictation"), null, keycap(t("Esc"))),
  );
  // Why the key could not be used (refused, or Coucou went back to Right Ctrl), kept until a new one works.
  const errorBox = h("div", { class: "hub-keyerror" });
  const showKeyError = (code: string) => {
    errorBox.textContent = code ? keyErrorText(code, status.platform) : "";
    errorBox.style.display = code ? "" : "none";
  };
  showKeyError(status.keyError ?? "");
  keysCard.append(errorBox);
  void onEvent<string>("flow-key-error", (code) => {
    if (errorBox.isConnected) showKeyError(code);
  });
  if (prefs.key === "custom" && status.keys !== "wayland") {
    for (const w of comboWarnings(prefs.keyCombo, status.platform)) {
      keysCard.append(h("div", { class: "hub-warn", text: warningText(w, status.platform) }));
    }
  }
  if (status.keys === "wayland") {
    keysCard.append(h("div", {
      class: "hub-warn",
      text: t("On Wayland, the desktop holds the dictation key for Coucou: Ctrl+Alt+V, or the keys you picked when it asked. The first paste asks once to let Coucou type for you."),
    }));
  } else if (status.keys !== "ok") {
    keysCard.append(h("div", { class: "hub-warn", text: t("Coucou can't watch the keyboard here: use the pill's microphone to dictate.") }));
  }
  page.append(anchor("flow.keys", keysCard));

  // ── Microphone ──
  page.append(label(t("Microphone")));
  const mics: [string, string][] = [["", t("System default")], ...status.mics.map((m): [string, string] => [m.name, m.name])];
  if (prefs.mic && !mics.some(([id]) => id === prefs.mic)) mics.push([prefs.mic, prefs.mic]);
  const micCard = card(row(t("Microphone"), t("The one Coucou listens to for dictation and calls."), select(mics, prefs.mic, (mic) => void ctx.setPrefs((p) => (p.mic = mic)))));
  // Silence while you speak (flow/hush.rs): Windows mutes each app on its own.
  if (status.platform === "windows") {
    micCard.append(
      divider(),
      row(t("Mute the computer while you speak"),
        t("Videos, music and calls go quiet while Coucou listens to you, then come back. Coucou's own sounds keep playing."),
        toggle(prefs.muteOthers, (on) => void ctx.setPrefs((p) => (p.muteOthers = on)))),
    );
  }
  page.append(anchor("flow.permission", micCard));

  // ── Recognition ──
  page.append(label(t("Recognition")));
  page.append(anchor("flow.recognition", card(
    row(t("Parakeet, on your computer"), t("The most accurate, offline, 25 languages. Downloaded once (about {0} MB).", { 0: number(status.models.downloadMb) }), modelsControl(ctx)),
    h("div", { class: "hub-note", text: t("Your voice never leaves this computer: Parakeet turns it into text here, and the recording is dropped as soon as it is pasted.") }),
  )));

  // ── Notetaker ──
  page.append(label(t("Notetaker")));
  page.append(anchor("flow.summary", card(
    row(t("Summaries"), null, select([["claude", t("Claude (your key)")], ["off", t("No summary")]], prefs.summaryEngine, (engine) => void ctx.setPrefs((p) => (p.summaryEngine = engine)))),
    h("div", { class: "hub-note", text: t("With Claude, the transcript (never the audio) goes to Anthropic with your key from Notch → Chat.") }),
    divider(),
    h("div", { class: "hub-note", text: t("Everything stays on this computer. Tell the people in the call that you are recording.") }),
  )));
  page.append(label(t("Speaker separation")));
  page.append(anchor("flow.speakers", speakerSeparation(ctx, "flowsettings")));
  page.append(label(t("Models")));
  page.append(anchor("flow.models", modelsCard(ctx)));

  // ── App ──
  page.append(label(t("App")));
  page.append(anchor("flow.app", card(
    row(t("Open this window when you open Coucou"), t("Not when Coucou starts with the computer."), toggle(prefs.openAtLaunch, (on) => void ctx.setPrefs((p) => (p.openAtLaunch = on)))),
  )));

  // ── Privacy ──
  page.append(label(t("Privacy")));
  const keep: [string, string][] = [["0", t("Don't keep")], ["7", t("7 days")], ["30", t("30 days")], ["365", t("1 year")], ["-1", t("Forever")]];
  const confirmRow = h("div", { class: "hub-row" });
  const privacy = card(
    row(t("Keep the history"), null, select(keep, String(prefs.keepDays), (v) => void ctx.setPrefs((p) => (p.keepDays = Number(v))))),
    divider(),
    confirmRow,
    h("div", { class: "hub-note", text: t("The history, the statistics and your notes stay on this computer, in Coucou's folder. Dictations are never saved as audio; a call's audio is deleted as soon as its transcript is written.") }),
  );
  const saveErase = pageSave(privacy);
  const erase = () => {
    clear(confirmRow);
    confirmRow.append(
      button(t("Erase the history"), () => void saveErase(() => FlowBridge.clear(false)), "", true),
      button(t("Erase everything"), () => {
        clear(confirmRow);
        confirmRow.append(
          h("span", { class: "hub-note", style: "flex:1", text: t("Erase the history and the statistics?") }),
          button(t("Erase everything"), () => {
            void saveErase(async () => {
              await FlowBridge.clear(true);
              erase();
            });
          }, "danger", true),
          button(t("Cancel"), erase, "", true),
        );
      }, "", true),
    );
  };
  erase();
  page.append(anchor("flow.privacy", privacy));
}

/**
 * The keys of a shortcut of one's own, and "Record": press the keys together
 * (Alt + Shift + F, Left Ctrl…), let go, and they are kept. Esc cancels.
 */
function shortcutRecorder(combo: string[], platform: "windows" | "linux", stored: Bindings | undefined, onDone: (combo: string[]) => void): HTMLElement {
  const cap = keycap(combo.length ? keyLabel(`custom:${combo.join("+")}`, platform) : "—");
  const record = button(t("Record"), () => start(), "", true);
  // Why the last recording was not kept.
  const why = h("span", { class: "hub-note", style: "color:#ff8a80;max-width:260px" });
  const el = h("div", { style: "display:flex;align-items:center;gap:8px" }, why, cap, record);
  let held = new Set<string>();
  // Everything pressed during the recording, not only what is held at the end.
  let everything: string[] = [];
  let seen: string[] = [];
  const stop = () => {
    window.removeEventListener("keydown", down, true);
    window.removeEventListener("keyup", up, true);
    record.textContent = t("Record");
    record.classList.remove("on");
  };
  const down = (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.code === "Escape") {
      stop();
      cap.textContent = combo.length ? keyLabel(`custom:${combo.join("+")}`, platform) : "—";
      return;
    }
    held.add(e.code);
    if (!everything.includes(e.code)) everything.push(e.code);
    seen = comboFromKeys([...held]);
    cap.textContent = seen.length ? keyLabel(`custom:${seen.join("+")}`, platform) : "…";
  };
  // Done once every key is up: what was held together is the shortcut.
  const up = (e: KeyboardEvent) => {
    e.preventDefault();
    held.delete(e.code);
    if (held.size > 0) return;
    stop();
    // The keys are checked as pressed (an unknown one is named, not dropped) and against Coucou's own shortcuts.
    const problem = comboProblem(everything, stored);
    if (problem) {
      why.textContent = problemText(problem, platform);
      cap.textContent = combo.length ? keyLabel(`custom:${combo.join("+")}`, platform) : "—";
      return;
    }
    if (seen.length) onDone(seen);
  };
  function start() {
    held = new Set();
    seen = [];
    everything = [];
    why.textContent = "";
    cap.textContent = t("Press the keys…");
    record.textContent = t("Cancel");
    record.classList.add("on");
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
  }
  return el;
}
