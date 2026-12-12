import type { ThreadUsage } from "~/api/types";

type Speed = NonNullable<ThreadUsage["outputSpeed"]>;

export function outputRate(speed: Speed): number | null {
  const micros = speed.elapsedMicros ?? speed.ms * 1000;
  const rate = speed.tokens * 1_000_000 / micros;
  return micros > 0 && rate > 0 && Number.isFinite(rate) ? rate : null;
}

export function outputSpeedHint(speed: Speed) {
  switch (speed.basis) {
    case "counterWindow": return "composer.speedCounter";
    case "turnAverage": return "composer.speedTurn";
    default: return speed.approximate ? "composer.speedApprox" : "composer.speedStreamed";
  }
}
