import { parseElicitationNumber } from "@kingscode/client/elicitationForm";
import { requestIdFromSecretItemId } from "@kingscode/client/kingsCodeAgentTools";
import {
  secretRequestAnswerInput,
  type SecretRequestItem,
} from "@t3tools/client-runtime/secret-request";
import {
  buildPendingUserInputAnswers,
  type PendingUserInputDraftAnswer,
} from "@t3tools/client-runtime/state/pending-user-input";
import type {
  CommandId,
  OrchestrationV2Command,
  OrchestrationV2UserInputQuestion,
  ProviderApprovalDecision,
  ProviderApprovalOption,
  ProviderUserInputAnswers,
  RuntimeRequestId,
  ThreadId,
} from "@t3tools/contracts";

const defaultApprovalOptions = [
  { decision: "decline", label: "Decline" },
  { decision: "accept", label: "Approve" },
  { decision: "cancel", label: "Cancel" },
  { decision: "acceptForSession", label: "Always allow this session" },
] satisfies readonly ProviderApprovalOption[];

/** Preserves provider labels and decisions, with the same primary actions and defaults as web. */
export function approvalOptions(
  options: readonly ProviderApprovalOption[] | undefined,
): readonly ProviderApprovalOption[] {
  if (options === undefined) return defaultApprovalOptions;
  const isPrimary = ({ decision }: ProviderApprovalOption) =>
    decision === "decline" || decision === "accept";
  return [...options.filter(isPrimary), ...options.filter((option) => !isPrimary(option))];
}

/** Chooses a native input from the parser's field type and available options. */
export function questionInput(question: OrchestrationV2UserInputQuestion) {
  const kind =
    question.inputType ??
    (question.options.length === 0 ? "text" : question.multiSelect ? "multipleChoice" : "choice");
  const options = question.options.map((option) => ({
    value: option.value ?? option.label,
    label: kind === "boolean" ? option.description : option.label,
    description:
      kind === "boolean" || option.description === option.label ? undefined : option.description,
  }));
  return { kind, options, acceptsText: question.allowCustomAnswer !== false };
}

/** Uses web's answer rules and catches invalid numeric drafts before dispatch. */
export function questionAnswers(
  questions: readonly OrchestrationV2UserInputQuestion[],
  drafts: Record<string, PendingUserInputDraftAnswer>,
) {
  if (
    questions.some((question) => {
      const value = drafts[question.id]?.customAnswer;
      return (
        (question.inputType === "number" || question.inputType === "integer") &&
        value?.trim() &&
        parseElicitationNumber(value, question.inputType === "integer") === undefined
      );
    })
  ) {
    return null;
  }
  return buildPendingUserInputAnswers(questions, drafts);
}

/** Packages approval decisions and question answers for web's runtime request command. */
export function buildResponseCommand(
  threadId: ThreadId,
  commandId: CommandId,
  requestId: RuntimeRequestId,
  response:
    | { readonly decision: ProviderApprovalDecision }
    | { readonly answers: ProviderUserInputAnswers },
): Extract<OrchestrationV2Command, { type: "runtime-request.respond" }> {
  return {
    type: "runtime-request.respond",
    commandId,
    threadId,
    requestId,
    ...("decision" in response ? { decision: response.decision } : { answers: response.answers }),
  };
}

/** Keeps values on the secret RPC and rejects item IDs that KingsCode cannot answer. */
export function buildSecretAnswer(
  item: SecretRequestItem,
  values?: Readonly<Record<string, string>>,
) {
  if (requestIdFromSecretItemId(item.id) === null) return null;
  return secretRequestAnswerInput(
    item,
    values === undefined ? { type: "decline" } : { type: "save", values },
  );
}
