// Separação de vozes: a sensibilidade do controle vira o limiar do diarizador
// (e volta), sempre dentro de 0.3–0.95.

import { test } from "node:test";
import assert from "node:assert/strict";

const { thresholdFromSensitivity, sensitivityFromThreshold, DIARIZE_THRESHOLD_MIN, DIARIZE_THRESHOLD_MAX } = await import("../src/core/flow.ts");

test("mais sensível é um limiar mais baixo, e as pontas são os limites", () => {
  assert.equal(thresholdFromSensitivity(0), DIARIZE_THRESHOLD_MAX);
  assert.equal(thresholdFromSensitivity(100), DIARIZE_THRESHOLD_MIN);
  assert.ok(thresholdFromSensitivity(70) < thresholdFromSensitivity(30));
});

test("fora de 0–100 o controle prende no limite", () => {
  assert.equal(thresholdFromSensitivity(-20), DIARIZE_THRESHOLD_MAX);
  assert.equal(thresholdFromSensitivity(500), DIARIZE_THRESHOLD_MIN);
  assert.equal(sensitivityFromThreshold(0.01), 100);
  assert.equal(sensitivityFromThreshold(3), 0);
});

test("o limiar padrão (0.7) vai e volta pelo controle sem mudar", () => {
  const s = sensitivityFromThreshold(0.7);
  assert.equal(s, 38);
  assert.ok(Math.abs(thresholdFromSensitivity(s) - 0.7) < 0.01);
});
