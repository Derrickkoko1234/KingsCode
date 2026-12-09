/**
 * How KingsCode's own agent tools (the daemon's `kingscode` MCP server) show up in the thread.
 *
 * - `request_secret` is stored as a user-input request whose schema carries an
 *   `x-kingscode-secret` card; the adapter shows it as the `secret_request` item the UI already
 *   renders, and answers it with the `secret_request.respond` RPC (the value never goes into the
 *   event log).
 * - Calls to the server's tools become `dynamic_tool` items, which the UI presents with T3's
 *   names, summaries and the agent's own words for `send_to_user`.
 */
import { SecretRequestError } from "@t3tools/contracts";
import type { OrchestrationV2TurnItem, SecretRequestAnswerInput } from "@t3tools/contracts";
import { resolveT3McpToolId } from "@t3tools/shared/t3McpToolPresentation";
import * as Schema from "effect/Schema";

import { DaemonRpcError } from "./daemonClient.ts";

/** Key the daemon stores a secret card under in a user-input request's schema. */
export const SECRET_SCHEMA_MARKER = "x-kingscode-secret";

const SECRET_ITEM_PREFIX = "item-secret-";
const isSecretRequestError = Schema.is(Schema.instanceOf(SecretRequestError));

type SecretRequestItem = Extract<OrchestrationV2TurnItem, { readonly type: "secret_request" }>;
type CommandExecutionItem = Extract<
  OrchestrationV2TurnItem,
  { readonly type: "command_execution" }
>;
type DynamicToolItem = Extract<OrchestrationV2TurnItem, { readonly type: "dynamic_tool" }>;

/** The fields every turn item has, which a secret card item is built on. */
export type SecretRequestItemBase = Omit<
  SecretRequestItem,
  | "type"
  | "label"
  | "reason"
  | "url"
  | "placeholder"
  | "delivery"
  | "fields"
  | "secretStatus"
  | "status"
>;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function optionalString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** The turn item id of the card for daemon request `requestId`. */
export function secretRequestItemId(requestId: string): string {
  return `${SECRET_ITEM_PREFIX}${requestId}`;
}

/** The daemon request id behind a secret card's item id, or null for any other item. */
export function requestIdFromSecretItemId(itemId: string): string | null {
  return itemId.startsWith(SECRET_ITEM_PREFIX) && itemId.length > SECRET_ITEM_PREFIX.length
    ? itemId.slice(SECRET_ITEM_PREFIX.length)
    : null;
}

type SecretCard = Pick<
  SecretRequestItem,
  "label" | "reason" | "url" | "placeholder" | "delivery" | "fields"
>;

/** The secret card a user-input request's schema carries, or null for an ordinary question. */
export function readSecretCard(requestedSchema: unknown): SecretCard | null {
  const card = isRecord(requestedSchema) ? requestedSchema[SECRET_SCHEMA_MARKER] : undefined;
  if (!isRecord(card)) return null;
  const label = optionalString(card.label);
  if (label === undefined) return null;
  const url = optionalString(card.url);
  const placeholder = optionalString(card.placeholder);
  const fields = Array.isArray(card.fields)
    ? card.fields.flatMap((field: unknown) => {
        if (!isRecord(field)) return [];
        const name = optionalString(field.name);
        const fieldLabel = optionalString(field.label);
        if (name === undefined || fieldLabel === undefined) return [];
        const fieldPlaceholder = optionalString(field.placeholder);
        return [
          {
            name,
            label: fieldLabel,
            ...(fieldPlaceholder === undefined ? {} : { placeholder: fieldPlaceholder }),
            ...(typeof field.secret === "boolean" ? { secret: field.secret } : {}),
          },
        ];
      })
    : [];
  return {
    label,
    reason: typeof card.reason === "string" ? card.reason : "",
    // Cards an agent asked for itself hand the value to that agent; KingsCode's own
    // `request_secret` saves it to a file.
    delivery: card.delivery === "agent" ? "agent" : "file",
    ...(url === undefined ? {} : { url }),
    ...(placeholder === undefined ? {} : { placeholder }),
    ...(fields.length === 0 ? {} : { fields }),
  };
}

/** A pending secret card from its stored request. */
export function buildSecretRequestItem(
  base: SecretRequestItemBase,
  card: SecretCard,
): SecretRequestItem {
  return { ...base, type: "secret_request", status: "running", ...card, secretStatus: "pending" };
}

/** The daemon's final status for a request, as the card shows it. */
export function secretStatusFromUserInput(status: string): SecretRequestItem["secretStatus"] {
  switch (status) {
    case "answered":
      return "saved";
    case "declined":
      return "declined";
    default:
      return "cancelled";
  }
}

/** The card after the daemon resolved its request; any other item is returned as it was. */
export function resolveSecretRequestItem<Item extends OrchestrationV2TurnItem>(
  item: Item,
  status: string,
  resolvedAt: SecretRequestItem["updatedAt"],
): Item | SecretRequestItem {
  if (item.type !== "secret_request") return item;
  const secretStatus = secretStatusFromUserInput(status);
  return {
    ...item,
    status: secretStatus === "saved" ? "completed" : "cancelled",
    secretStatus,
    completedAt: resolvedAt,
    updatedAt: resolvedAt,
  };
}

/** What `secrets.answerRequest` carries. */
export type SecretAnswerPayload = SecretRequestAnswerInput;

/** Parameters of the daemon's `secret_request.respond` for a card answer. */
export interface SecretRespondParams {
  readonly threadId: string;
  readonly requestId: string;
  readonly action: "save" | "decline";
  readonly values?: Readonly<Record<string, string>>;
}

/**
 * @throws SecretRequestError when the item is not a secret card or the answer reads a secret
 *   provider, which KingsCode does not have.
 */
export function secretAnswerToDaemonParams(input: SecretRequestAnswerInput): SecretRespondParams {
  const requestId = requestIdFromSecretItemId(input.turnItemId);
  if (requestId === null) throw new SecretRequestError({ reason: "not_found" });
  const { answer } = input;
  if (answer.type === "decline") {
    return { threadId: input.threadId, requestId, action: "decline" };
  }
  if (answer.type === "reference") {
    throw new SecretRequestError({ reason: "reference_unreadable" });
  }
  return {
    threadId: input.threadId,
    requestId,
    action: "save",
    values: "secret" in answer ? { "": answer.secret } : answer.values,
  };
}

/** The card's failure reason for a daemon error; the message never includes the value. */
export function secretRequestErrorFrom(error: unknown): SecretRequestError {
  if (isSecretRequestError(error)) return error;
  if (error instanceof DaemonRpcError) {
    switch (error.code) {
      case "not_found":
        return new SecretRequestError({ reason: "not_found" });
      case "agent_stopped":
        return new SecretRequestError({ reason: "agent_stopped" });
      case "invalid_params":
        return new SecretRequestError({ reason: "fields_mismatch" });
    }
  }
  return new SecretRequestError({ reason: "store_failed" });
}

/**
 * The name of the KingsCode tool a call's title names, or null for any other call. Claude titles
 * a call `mcp__kingscode__request_secret` (with `: <detail>` when the input has a url or path);
 * ACP agents word it their own way (`Tool: kingscode/request_secret`, OpenCode's
 * `kingscode_request_secret`).
 */
export function kingsCodeToolNameFromTitle(title: string): string | null {
  const colon = title.indexOf(":");
  const beforeColon = colon === -1 ? "" : title.slice(0, colon).trim();
  const afterColon = colon === -1 ? "" : title.slice(colon + 1).trim();
  const rawCandidates = [title, beforeColon, afterColon];
  const candidates = [
    ...rawCandidates,
    ...rawCandidates.map((part) =>
      /^kingscode[_-]/i.test(part) ? part.replace(/^kingscode[_-]/i, "") : "",
    ),
  ];
  for (const candidate of candidates) {
    if (candidate !== "" && resolveT3McpToolId(candidate) !== null) return candidate;
  }
  return null;
}

/**
 * Presents a call to one of KingsCode's tools as the `dynamic_tool` item the UI resolves T3's
 * presentation from. Any other item is returned unchanged.
 */
export function presentKingsCodeToolItem(
  item: OrchestrationV2TurnItem,
  rawInput: unknown,
): OrchestrationV2TurnItem {
  if (item.type !== "command_execution") return item;
  const toolName = kingsCodeToolNameFromTitle(item.title ?? "");
  if (toolName === null) return item;
  return toDynamicToolItem(item, toolName, rawInput);
}

function toDynamicToolItem(
  item: CommandExecutionItem,
  toolName: string,
  rawInput: unknown,
): DynamicToolItem {
  const {
    type: _type,
    input,
    output,
    outputOmitted,
    outputIndicatesFailure: _outputIndicatesFailure,
    exitCode: _exitCode,
    monitor: _monitor,
    completionWake: _completionWake,
    ...common
  } = item;
  const hasRawInput = isRecord(rawInput) && Object.keys(rawInput).length > 0;
  return {
    ...common,
    type: "dynamic_tool",
    toolName,
    input: hasRawInput ? rawInput : input,
    ...(output === undefined ? {} : { output }),
    ...(outputOmitted === true ? { outputOmitted } : {}),
  };
}
