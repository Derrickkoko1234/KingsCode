/** The sprite uses one column per chassis and one row per finish in signed asset order. */
import * as Schema from "effect/Schema";
import { useLocalStorage } from "../../hooks/useLocalStorage";

export const BOT_SHAPES = ["ClassicPod", "ByteBox", "AegisMech", "NekoCore", "OrbiHalo"] as const;
export const BOT_FINISHES = [
  "SatinGraphite",
  "PearlWhite",
  "MidnightCobalt",
  "RoyalGold",
  "RetroCRT",
] as const;

const Motion = Schema.Literals(["system", "full", "gentle", "reduced"]);

/** Motion follows this device, independently of the bot's shared profile. */
export function useKingsBotMotion() {
  return useLocalStorage("kingscode:bots:motion", "system", Motion);
}
