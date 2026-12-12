/**
 * Pure ACP form elicitation parser and answer serializer for KingsCode's web adapter.
 * Ports T3's `parseElicitationForm` without `effect-acp` dependencies so both ACP
 * `elicitation/create` forms and native Claude `AskUserQuestion` schemas render and submit
 * through the UI's question cards.
 */
import type {
  OrchestrationV2UserInputQuestion,
  ProviderUserInputAnswers,
} from "@t3tools/contracts";

/** Primitive or string-array value accepted inside an ACP elicitation response `content` map. */
export type ElicitationContentValue = string | number | boolean | ReadonlyArray<string>;

/** Result payload returned to an ACP agent for an `elicitation/create` request. */
export type ElicitationResponse =
  | {
      readonly action: "accept";
      readonly content?: Record<string, ElicitationContentValue>;
    }
  | { readonly action: "decline" }
  | { readonly action: "cancel" };

type Field =
  | { readonly kind: "text" }
  | { readonly kind: "number"; readonly integer: boolean }
  | { readonly kind: "boolean" }
  | { readonly kind: "choice"; readonly values: ReadonlySet<string> }
  | {
      readonly kind: "multiChoice";
      readonly values: ReadonlySet<string>;
      readonly minItems: number;
      readonly maxItems: number;
    };

type Option = OrchestrationV2UserInputQuestion["options"][number];

/** A form as the user answers it, and the elicitation response their answers make. */
export interface ElicitationQuestionForm {
  readonly questions: ReadonlyArray<OrchestrationV2UserInputQuestion>;
  readonly respond: (answers: ProviderUserInputAnswers) => ElicitationResponse;
}

/** Parsed ACP form elicitation with its UI questions and typed content serializer. */
export interface ElicitationForm {
  readonly questions: ReadonlyArray<OrchestrationV2UserInputQuestion>;
  /**
   * Types answers as the schema declares them. Unknown keys and options are
   * dropped, as is an answer that does not fit its field. Returns undefined
   * when a required field is left without a valid answer.
   */
  readonly content: (
    answers: ProviderUserInputAnswers,
  ) => Record<string, ElicitationContentValue> | undefined;
}

function unknownRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function text(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

/** All of `entries` as options, or undefined when any entry cannot be one. */
function choiceOptions(
  entries: unknown,
  toOption: (entry: unknown) => Option | undefined,
): Option[] | undefined {
  if (!Array.isArray(entries) || entries.length === 0) return undefined;
  const options = entries.map(toOption);
  return options.every((option) => option !== undefined) ? options : undefined;
}

function enumOptions(entries: unknown): Option[] | undefined {
  if (
    !Array.isArray(entries) ||
    entries.length === 0 ||
    !entries.every((value): value is string => typeof value === "string")
  )
    return undefined;
  const counts = new Map<string, number>();
  for (const value of entries) counts.set(value.trim(), (counts.get(value.trim()) ?? 0) + 1);
  const options = entries.map((value) => {
    const plain = value.trim();
    const label = plain !== "" && counts.get(plain) === 1 ? plain : JSON.stringify(value);
    return { label, description: label, value };
  });
  // A quoted fallback can collide with a literal label; quote every value in that case.
  return new Set(options.map((option) => option.label)).size === options.length
    ? options
    : options.map((option) => {
        const label = JSON.stringify(option.value);
        return { ...option, label, description: label };
      });
}

/** Titled entries (`oneOf` on strings, `anyOf` on array items) carry a title for their `const`. */
function titledOption(entry: unknown): Option | undefined {
  const option = unknownRecord(entry);
  const label = text(option?.title) ?? text(option?.const);
  return typeof option?.const === "string" && label !== undefined
    ? { label, description: text(option.description) ?? label, value: option.const }
    : undefined;
}

function parseField(
  property: Readonly<Record<string, unknown>>,
): { readonly field: Field; readonly options: Option[] } | undefined {
  switch (property.type) {
    case "string": {
      // ACP treats a null `enum` or `oneOf` like an omitted one.
      if ((property.enum ?? property.oneOf ?? undefined) === undefined) {
        return { field: { kind: "text" }, options: [] };
      }
      const options = Array.isArray(property.oneOf)
        ? choiceOptions(property.oneOf, titledOption)
        : enumOptions(property.enum);
      return options === undefined
        ? undefined
        : {
            field: { kind: "choice", values: new Set(options.map(optionValue)) },
            options,
          };
    }
    case "array": {
      // String items list plain values in `enum`; titled items list `{ const, title }` in `anyOf`.
      const items = unknownRecord(property.items);
      const options =
        items?.type === "string"
          ? enumOptions(items.enum)
          : items !== undefined && items.type === undefined
            ? choiceOptions(items.anyOf, titledOption)
            : undefined;
      if (options === undefined) return undefined;
      const values = new Set(options.map(optionValue));
      const minItems = typeof property.minItems === "number" ? property.minItems : 0;
      const maxItems = typeof property.maxItems === "number" ? property.maxItems : Infinity;
      // Empty-only questions carry no choice worth asking.
      if (maxItems === 0 || minItems > maxItems || minItems > values.size) return undefined;
      return { field: { kind: "multiChoice", values, minItems, maxItems }, options };
    }
    case "boolean":
      return {
        field: { kind: "boolean" },
        options: [
          { label: "true", description: "Yes", value: "true" },
          { label: "false", description: "No", value: "false" },
        ],
      };
    case "number":
    case "integer":
      return { field: { kind: "number", integer: property.type === "integer" }, options: [] };
    default:
      return undefined;
  }
}

function optionValue(option: Option): string {
  return option.value ?? option.label;
}

/** Applies ACP's numeric answer conversion to a draft or a submitted value. */
export function parseElicitationNumber(answer: unknown, integer: boolean): number | undefined {
  const parsed =
    typeof answer === "number"
      ? answer
      : typeof answer === "string" && answer.trim().length > 0
        ? Number(answer.trim())
        : Number.NaN;
  return Number.isFinite(parsed) && (!integer || Number.isInteger(parsed)) ? parsed : undefined;
}

function typedAnswer(field: Field, answer: unknown): ElicitationContentValue | undefined {
  switch (field.kind) {
    case "text":
      return typeof answer === "string" ? answer : undefined;
    case "boolean":
      if (typeof answer === "boolean") return answer;
      return answer === "true" ? true : answer === "false" ? false : undefined;
    case "number":
      return parseElicitationNumber(answer, field.integer);
    case "choice":
      return typeof answer === "string" && field.values.has(answer) ? answer : undefined;
    case "multiChoice": {
      if (!Array.isArray(answer)) return undefined;
      const selected = [
        ...new Set(
          answer.filter(
            (entry): entry is string => typeof entry === "string" && field.values.has(entry),
          ),
        ),
      ];
      // `[]` is an explicit empty selection, but a selection of only unknown
      // options is not one.
      if (selected.length === 0 && answer.length > 0) return undefined;
      return selected.length >= field.minItems && selected.length <= field.maxItems
        ? selected
        : undefined;
    }
  }
}

function requiredIds(schema: Readonly<Record<string, unknown>> | undefined): ReadonlySet<string> {
  return new Set(
    Array.isArray(schema?.required)
      ? schema.required.filter((key): key is string => typeof key === "string")
      : [],
  );
}

/**
 * Applies the schema's `required` list to a form mapped outside `parseElicitationForm`: a single
 * choice the schema leaves optional can be skipped, and one it requires must be answered.
 */
export function withOptionalChoices(
  form: ElicitationQuestionForm,
  requestedSchema: unknown,
): ElicitationQuestionForm {
  const schema = unknownRecord(requestedSchema);
  const properties = unknownRecord(schema?.properties) ?? {};
  const required = requiredIds(schema);
  return {
    questions: form.questions.map((question) =>
      question.required === undefined &&
      question.multiSelect !== true &&
      question.options.length > 0 &&
      Object.hasOwn(properties, question.id) &&
      !required.has(question.id)
        ? { ...question, required: false }
        : question,
    ),
    respond: (answers) =>
      form.questions.some(
        (question) => required.has(question.id) && !Object.hasOwn(answers, question.id),
      )
        ? { action: "cancel" }
        : form.respond(answers),
  };
}

function collectCompanions(
  fields: ReadonlyMap<string, Field>,
  required: ReadonlySet<string>,
): Map<string, string> {
  // An optional `<id>__other`, `<id>_other`, or `<id>_custom` text field is the free-text
  // answer to optional single choice `<id>`: ask them as one question and send custom text to the
  // companion. Multi-select keeps both fields, since it can answer with options and text.
  const companions = new Map<string, string>();
  for (const [id, field] of fields) {
    if (field.kind !== "choice" || required.has(id)) continue;
    const companionId = [`${id}__other`, `${id}_other`, `${id}_custom`].find(
      (candidate) => fields.get(candidate)?.kind === "text" && !required.has(candidate),
    );
    if (companionId !== undefined) {
      companions.set(id, companionId);
    }
  }
  return companions;
}

/**
 * Parses an ACP form elicitation JSON Schema into UI questions and a typed content serializer.
 * Returns `undefined` when any property cannot be represented as a form field or has an untrimmed
 * id; `allowOther` lets single choices accept free text directly under their own field id.
 */
export function parseElicitationForm(
  requestedSchema: unknown,
  message: string,
  { allowOther = false }: { readonly allowOther?: boolean } = {},
): ElicitationForm | undefined {
  const schema = unknownRecord(requestedSchema);
  const required = requiredIds(schema);
  const fields = new Map<string, Field>();
  const parsedFields: Array<{
    readonly id: string;
    readonly property: Readonly<Record<string, unknown>>;
    readonly options: Option[];
  }> = [];
  for (const [id, value] of Object.entries(unknownRecord(schema?.properties) ?? {})) {
    const property = unknownRecord(value);
    const parsed = property === undefined ? undefined : parseField(property);
    // Question ids must survive the contract's trim to round-trip answers.
    if (property === undefined || parsed === undefined || text(id) !== id) return undefined;
    fields.set(id, parsed.field);
    parsedFields.push({ id, property, options: parsed.options });
  }
  const companions = collectCompanions(fields, required);
  const folded = new Set(companions.values());
  const questions: OrchestrationV2UserInputQuestion[] = [];
  const fallbackMessage = text(message) !== undefined ? message : "Input requested";
  for (const { id, property, options } of parsedFields) {
    if (folded.has(id)) continue;
    const field = fields.get(id);
    const kind = field?.kind;
    // A field's title labels its prompt, but agents such as Antigravity put the whole question in
    // the title and leave the prompt out: ask the title then, not the form's generic message.
    const title = text(property.title);
    const description = text(property.description);
    questions.push({
      id,
      header: (description !== undefined ? title : undefined) ?? `Question ${questions.length + 1}`,
      question: description ?? title ?? fallbackMessage,
      options,
      ...(field?.kind === "number" ? { inputType: field.integer ? "integer" : "number" } : {}),
      ...(kind === "boolean" ? { inputType: "boolean" } : {}),
      ...(kind === "text" ||
      kind === "number" ||
      companions.has(id) ||
      (allowOther && kind === "choice")
        ? {}
        : { allowCustomAnswer: false }),
      ...(kind === "multiChoice" ? { multiSelect: true } : {}),
      // An empty selection answers "none" unless the schema demands a choice.
      ...(field?.kind === "multiChoice" && field.minItems > 0 && required.has(id)
        ? { required: true }
        : {}),
      ...(kind !== "multiChoice" && !required.has(id) ? { required: false } : {}),
    });
  }
  return {
    questions,
    content: (answers) => {
      const entries: Array<[string, ElicitationContentValue]> = [];
      for (const [id, field] of fields) {
        if (folded.has(id)) continue;
        const answer = Object.hasOwn(answers, id) ? answers[id] : undefined;
        const typed = answer === undefined ? undefined : typedAnswer(field, answer);
        const companionId = companions.get(id);
        if (typed !== undefined) entries.push([id, typed]);
        else if (
          allowOther &&
          field.kind === "choice" &&
          typeof answer === "string" &&
          answer.trim() !== ""
        ) {
          entries.push([id, answer]);
        } else if (companionId !== undefined && typeof answer === "string") {
          entries.push([companionId, answer]);
        } else if (required.has(id)) return undefined;
      }
      // Own properties for every field, `__proto__` included; assigning to
      // `{}` would hit its inherited setter instead.
      return Object.fromEntries(entries);
    },
  };
}

/**
 * Maps stored ACP `content` back onto UI question ids so folded companion answers (e.g.
 * `question_0_custom`) attach to their parent question id (`question_0`) in timeline history.
 */
/** A chosen option shows as its label: `oneOf` choices answer with a `const` such as "1". */
function answerLabels(question: OrchestrationV2UserInputQuestion, answer: unknown): unknown {
  const labelOf = (value: unknown) =>
    typeof value === "string"
      ? (question.options.find((option) => option.value === value)?.label ?? value)
      : value;
  return Array.isArray(answer) ? answer.map(labelOf) : labelOf(answer);
}

export function answersFromElicitationContent(
  requestedSchema: unknown,
  message: string,
  content: unknown,
): ProviderUserInputAnswers | undefined {
  const record = unknownRecord(content);
  if (record === undefined) return undefined;
  const schema = unknownRecord(requestedSchema);
  const required = requiredIds(schema);
  const fields = new Map<string, Field>();
  for (const [id, value] of Object.entries(unknownRecord(schema?.properties) ?? {})) {
    const property = unknownRecord(value);
    const parsed = property === undefined ? undefined : parseField(property);
    if (property === undefined || parsed === undefined || text(id) !== id) {
      return record;
    }
    fields.set(id, parsed.field);
  }
  const companions = collectCompanions(fields, required);
  const form = parseElicitationForm(requestedSchema, message);
  if (form === undefined || form.questions.length === 0) {
    return record;
  }
  const entries: Array<[string, unknown]> = [];
  for (const question of form.questions) {
    if (Object.hasOwn(record, question.id)) {
      entries.push([question.id, answerLabels(question, record[question.id])]);
      continue;
    }
    const companionId = companions.get(question.id);
    if (companionId !== undefined && Object.hasOwn(record, companionId)) {
      entries.push([question.id, record[companionId]]);
    }
  }
  return Object.fromEntries(entries);
}
