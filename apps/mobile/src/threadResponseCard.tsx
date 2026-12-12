import {
  secretRequestFailureMessage,
  secretRequestInputs,
  type SecretRequestItem,
} from "@t3tools/client-runtime/secret-request";
import {
  isPendingUserInputOptionSelected,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@t3tools/client-runtime/state/pending-user-input";
import {
  CommandId,
  SecretRequestError,
  type OrchestrationV2UserInputQuestion,
  type ProviderUserInputAnswers,
  type SecretRequestAnswerInput,
  type ThreadId,
} from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { useEffect, useRef, useState, type ComponentRef, type ReactNode } from "react";
import { ActivityIndicator, Platform, StyleSheet, Text, TextInput, View } from "react-native";

import { IconTile, spacing, useBrowserColors } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import {
  approvalOptions,
  buildResponseCommand,
  buildSecretAnswer,
  questionAnswers,
  questionInput,
} from "./threadResponses.ts";
import type { ResponseRow } from "./threadTimeline.ts";
import type { ThreadSession } from "./watchThread.ts";

/** Submits the selected response while the streamed request remains pending. */
export function ThreadResponseCard({
  row,
  session,
  threadId,
  renderPrompt,
  sourceTitle,
  readOnly = false,
}: {
  readonly row: ResponseRow;
  readonly session: ThreadSession | undefined;
  readonly threadId: ThreadId;
  readonly renderPrompt: (text: string) => ReactNode;
  readonly sourceTitle?: string;
  readonly readOnly?: boolean;
}) {
  const colors = useBrowserColors();
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [error, setError] = useState<string>();
  const submitting = useRef(false);
  const unavailable = row.type === "unavailable" || ("canRespond" in row && !row.canRespond);
  const disabled = isSubmitting || !session || unavailable || readOnly;

  function submit(action: (liveSession: ThreadSession) => Promise<void>) {
    if (disabled || submitting.current || !session) return;
    submitting.current = true;
    setIsSubmitting(true);
    setError(undefined);
    void action(session)
      .catch((failure: unknown) => {
        if (row.type === "secret") {
          setError(
            failure instanceof SecretRequestError &&
              (failure.reason === "not_found" || failure.reason === "already_answered")
              ? "This secret request may have been answered elsewhere."
              : secretRequestFailureMessage(failure),
          );
        } else {
          setError("Could not submit the response.");
        }
      })
      .finally(() => {
        submitting.current = false;
        setIsSubmitting(false);
      });
  }

  return (
    <View style={[styles.card, { backgroundColor: colors.card, borderColor: colors.line }]}>
      <View style={styles.request}>
        <IconTile
          name={
            row.type === "secret"
              ? { ios: "lock.fill", android: "lock" }
              : row.type === "question"
                ? { ios: "questionmark.bubble.fill", android: "help" }
                : { ios: "hand.raised.fill", android: "pan_tool" }
          }
          color={row.type === "approval" ? colors.action : colors.accent}
        />
        <View style={styles.caption}>
          <Text accessibilityRole="header" style={[styles.heading, { color: colors.text }]}>
            {row.title}
          </Text>
          {sourceTitle && <Text style={{ color: colors.muted }}>From {sourceTitle}</Text>}
        </View>
        {isSubmitting && <ActivityIndicator accessibilityLabel="Submitting response" />}
      </View>
      {(row.type !== "question" || readOnly) &&
        row.prompts.length > 0 &&
        renderPrompt(row.prompts.join("\n\n"))}
      {readOnly || unavailable ? (
        <Text style={{ color: colors.muted }}>
          This request cannot be answered from this thread view.
        </Text>
      ) : !session ? (
        <Text style={{ color: colors.muted }}>Waiting for a live thread connection…</Text>
      ) : null}
      {!readOnly && row.type === "approval" && (
        <View style={styles.actions}>
          {approvalOptions(row.options).map(({ decision, label, warning }) => (
            <ThreadActionButton
              key={decision}
              label={label}
              detail={warning}
              tone={
                decision === "accept" && !warning
                  ? "primary"
                  : decision === "decline"
                    ? "danger"
                    : "normal"
              }
              disabled={disabled}
              onPress={() =>
                submit((liveSession) =>
                  liveSession.dispatch(
                    buildResponseCommand(threadId, CommandId.make(randomUUID()), row.requestId, {
                      decision,
                    }),
                  ),
                )
              }
            />
          ))}
        </View>
      )}
      {!readOnly && row.type === "question" && (
        <QuestionForm
          questions={row.questions}
          disabled={disabled}
          answer={(answers) =>
            submit((liveSession) =>
              liveSession.dispatch(
                buildResponseCommand(threadId, CommandId.make(randomUUID()), row.requestId, {
                  answers,
                }),
              ),
            )
          }
        />
      )}
      {!readOnly && row.type === "secret" && (
        <SecretForm
          item={row.item}
          disabled={disabled}
          answer={(input) => submit((liveSession) => liveSession.answerSecret(input))}
        />
      )}
      {error && (
        <Text accessibilityRole="alert" style={{ color: colors.danger }}>
          {error}
        </Text>
      )}
    </View>
  );
}

function QuestionForm({
  questions,
  disabled,
  answer,
}: {
  readonly questions: readonly OrchestrationV2UserInputQuestion[];
  readonly disabled: boolean;
  readonly answer: (answers: ProviderUserInputAnswers) => void;
}) {
  const colors = useBrowserColors();
  const [drafts, setDrafts] = useState<Record<string, PendingUserInputDraftAnswer>>(() =>
    Object.fromEntries(
      questions.map(({ id, initialAnswer }) => [id, { customAnswer: initialAnswer }]),
    ),
  );
  const answers = questionAnswers(questions, drafts);
  return (
    <View style={styles.fields}>
      {questions.map((question) => {
        const { id, header, question: prompt } = question;
        const fieldLabel = header === prompt ? prompt : `${header}. ${prompt}`;
        const input = questionInput(question);
        const draft = drafts[id];
        const showOptions = input.options.length > 0;
        const isNumeric = input.kind === "number" || input.kind === "integer";
        return (
          <View key={id} style={styles.field}>
            {header !== prompt && (
              <Text style={[styles.heading, { color: colors.text }]}>{header}</Text>
            )}
            <Text style={[styles.prompt, { color: colors.text }]}>{prompt}</Text>
            {showOptions && (
              <View style={styles.options}>
                {input.options.map(({ value, label, description }) => (
                  <ThreadActionButton
                    key={value}
                    label={label}
                    accessibilityLabel={`${fieldLabel} ${label}`}
                    detail={description}
                    role={input.kind === "multipleChoice" ? "checkbox" : "radio"}
                    checked={isPendingUserInputOptionSelected(question, draft, value)}
                    disabled={disabled}
                    onPress={() =>
                      setDrafts((current) => ({
                        ...current,
                        [id]: togglePendingUserInputOptionSelection(question, current[id], value),
                      }))
                    }
                  />
                ))}
                {question.required === false &&
                  !question.multiSelect &&
                  !!draft?.selectedOptionValues?.length && (
                    <ThreadActionButton
                      label="Clear selection"
                      accessibilityLabel={`Clear selection for ${fieldLabel}`}
                      disabled={disabled}
                      onPress={() => setDrafts((current) => ({ ...current, [id]: {} }))}
                    />
                  )}
              </View>
            )}
            {input.acceptsText && (
              <TextInput
                accessibilityLabel={showOptions ? `${fieldLabel} Custom answer` : fieldLabel}
                editable={!disabled}
                multiline={!isNumeric}
                keyboardType={
                  isNumeric
                    ? Platform.select({ ios: "numbers-and-punctuation", default: "numeric" })
                    : "default"
                }
                placeholder={
                  showOptions
                    ? "Custom answer"
                    : input.kind === "integer"
                      ? "Whole number"
                      : isNumeric
                        ? "Number"
                        : "Answer"
                }
                placeholderTextColor={colors.muted}
                value={draft?.customAnswer ?? ""}
                onChangeText={(value) =>
                  setDrafts((current) => ({
                    ...current,
                    [id]: setPendingUserInputCustomAnswer(question, current[id], value),
                  }))
                }
                style={[styles.input, { backgroundColor: colors.raised, color: colors.text }]}
              />
            )}
          </View>
        );
      })}
      <View style={styles.actions}>
        <ThreadActionButton
          label="Submit answers"
          tone="primary"
          disabled={disabled || answers === null}
          onPress={() => {
            if (answers !== null) answer(answers);
          }}
        />
      </View>
    </View>
  );
}

function SecretForm({
  item,
  disabled,
  answer,
}: {
  readonly item: SecretRequestItem;
  readonly disabled: boolean;
  readonly answer: (input: SecretRequestAnswerInput) => void;
}) {
  const colors = useBrowserColors();
  const values = useRef(new Map<string, string>());
  const inputs = useRef(new Map<string, ComponentRef<typeof TextInput>>());
  const [error, setError] = useState<string>();
  const [inputRevision, setInputRevision] = useState(0);

  useEffect(() => {
    const currentValues = values.current;
    const currentInputs = inputs.current;
    return () => {
      currentValues.clear();
      for (const input of currentInputs.values()) input.clear();
    };
  }, [disabled]);

  function submit(save: boolean) {
    if (disabled) return;
    const input = buildSecretAnswer(item, save ? Object.fromEntries(values.current) : undefined);
    if (!input) {
      setError(
        save ? "Enter a value for each secret field." : "This secret request is unavailable.",
      );
      return;
    }
    // Drop the local draft before dispatch so a timeout cannot retain it in the form.
    values.current.clear();
    for (const field of inputs.current.values()) field.clear();
    // React Native also caches the last native text, so replace each input after dispatch.
    setInputRevision((revision) => revision + 1);
    setError(undefined);
    answer(input);
  }

  return (
    <View style={styles.fields}>
      {secretRequestInputs(item).map(({ key, label, placeholder }) => (
        <View key={key} style={styles.field}>
          <Text style={[styles.heading, { color: colors.text }]}>{label}</Text>
          <TextInput
            key={inputRevision}
            ref={(input) => {
              if (input) inputs.current.set(key, input);
              else inputs.current.delete(key);
            }}
            accessibilityLabel={label}
            autoComplete="off"
            autoCorrect={false}
            autoCapitalize="none"
            textContentType="none"
            spellCheck={false}
            secureTextEntry
            editable={!disabled}
            placeholder={placeholder}
            placeholderTextColor={colors.muted}
            onChangeText={(value) => {
              if (!disabled) values.current.set(key, value);
            }}
            style={[styles.input, { backgroundColor: colors.raised, color: colors.text }]}
          />
        </View>
      ))}
      {error && (
        <Text accessibilityRole="alert" style={{ color: colors.danger }}>
          {error}
        </Text>
      )}
      <View style={styles.actions}>
        <ThreadActionButton
          label="Decline"
          accessibilityLabel="Decline secret request"
          disabled={disabled}
          onPress={() => submit(false)}
        />
        <ThreadActionButton
          label="Submit secret"
          tone="primary"
          disabled={disabled}
          onPress={() => submit(true)}
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  card: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 20,
    gap: spacing.md,
    padding: spacing.lg,
  },
  request: { flexDirection: "row", alignItems: "center", gap: spacing.md },
  caption: { flex: 1, gap: 2 },
  heading: { fontSize: 16, fontWeight: "600" },
  prompt: { fontSize: 16, lineHeight: 22 },
  options: { gap: spacing.sm },
  fields: { gap: 12 },
  field: { gap: 6 },
  actions: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  input: {
    borderRadius: 12,
    minHeight: 44,
    maxHeight: 120,
    padding: 10,
    fontSize: 16,
    textAlignVertical: "top",
  },
});
