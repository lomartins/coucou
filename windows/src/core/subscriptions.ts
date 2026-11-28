// The chat on the user's own subscription, as the island sees it: which
// providers answer through their terminal tool (cli_relay.rs), asked of Rust
// and kept until the next ask.

import { Bridge, type SubscriptionStatus } from "./bridge";
import { choosesModel } from "./providers";
import type { Settings } from "./state";

let rows: SubscriptionStatus[] = [];

/** Asks Rust again (it looks for the tools on every call). */
export async function loadSubscriptions(): Promise<SubscriptionStatus[]> {
  rows = (await Bridge.subscriptionStatus()) ?? rows;
  return rows;
}

export function setSubscriptions(next: SubscriptionStatus[] | null | undefined) {
  if (next) rows = next;
}

export function subscription(provider: string): SubscriptionStatus | undefined {
  return rows.find((r) => r.provider === provider);
}

/** The providers whose switch is on. */
export function subscribedProviders(): Set<string> {
  return new Set(rows.filter((r) => r.on).map((r) => r.provider));
}

/** The model chip: the tool's name when it answers (with the model, for the tools that take one). */
export function chipLabel(settings: Settings, model: string): string {
  const sub = subscription(settings.chatProvider);
  if (!sub?.on) return model;
  // Hermes' ids open with the provider it goes through ("anthropic:…"): the chip is
  // narrow, and the model's own name is the part that tells them apart.
  const name = settings.chatProvider === "hermes" ? model.slice(model.indexOf(":") + 1) : model;
  return choosesModel(settings.chatProvider) && name ? `${name} · ${sub.tool}` : sub.tool;
}
