import { describe, expect, it } from "vite-plus/test";

import {
  answersFromElicitationContent,
  parseElicitationForm,
  withOptionalChoices,
} from "./elicitationForm.ts";

describe("parseElicitationForm", () => {
  it("parses single-select enum and oneOf schemas and serializes valid choices", () => {
    const form = parseElicitationForm(
      {
        type: "object",
        properties: {
          tier: {
            type: "string",
            title: "Plan Tier",
            description: "Which tier?",
            oneOf: [
              { const: "free", title: "Free", description: "Basic plan" },
              { const: "pro", title: "Pro", description: "Full plan" },
            ],
          },
          mode: {
            type: "string",
            enum: ["fast", "thorough"],
          },
        },
        required: ["tier"],
      },
      "Choose options",
    );
    expect(form).toBeDefined();
    expect(form?.questions).toEqual([
      {
        id: "tier",
        header: "Plan Tier",
        question: "Which tier?",
        options: [
          { label: "Free", description: "Basic plan", value: "free" },
          { label: "Pro", description: "Full plan", value: "pro" },
        ],
        allowCustomAnswer: false,
      },
      {
        id: "mode",
        header: "Question 2",
        question: "Choose options",
        options: [
          { label: "fast", description: "fast", value: "fast" },
          { label: "thorough", description: "thorough", value: "thorough" },
        ],
        allowCustomAnswer: false,
        required: false,
      },
    ]);
    expect(form?.content({ tier: "pro" })).toEqual({ tier: "pro" });
    expect(form?.content({ tier: "pro", mode: "fast" })).toEqual({ tier: "pro", mode: "fast" });
    expect(form?.content({ tier: "unknown" })).toBeUndefined();
  });

  it("parses multi-select arrays with minItems/maxItems and rejects unknown options", () => {
    const form = parseElicitationForm(
      {
        type: "object",
        properties: {
          targets: {
            type: "array",
            title: "Targets",
            minItems: 1,
            items: {
              anyOf: [
                { const: "web", title: "Web" },
                { const: "mobile", title: "Mobile" },
              ],
            },
          },
          extras: {
            type: "array",
            items: { type: "string", enum: ["lint", "test"] },
          },
        },
        required: ["targets"],
      },
      "Select targets",
    );
    expect(form).toBeDefined();
    expect(form?.questions.map((q) => [q.id, q.multiSelect, q.required])).toEqual([
      ["targets", true, true],
      ["extras", true, undefined],
    ]);
    expect(form?.content({ targets: ["web", "mobile"], extras: [] })).toEqual({
      targets: ["web", "mobile"],
      extras: [],
    });
    expect(form?.content({ targets: [], extras: [] })).toBeUndefined();
    expect(form?.content({ targets: ["desktop"] })).toBeUndefined();
  });

  it("folds _custom, _other, and __other companion fields for single-select only", () => {
    const form = parseElicitationForm(
      {
        type: "object",
        properties: {
          question_0: {
            type: "string",
            title: "Database",
            description: "Which database?",
            oneOf: [
              { const: "Postgres", title: "Postgres" },
              { const: "SQLite", title: "SQLite" },
            ],
          },
          question_0_custom: {
            type: "string",
            title: "Other",
            description: "Type your own answer.",
          },
          question_1: {
            type: "array",
            title: "Features",
            description: "Which features?",
            items: {
              anyOf: [{ const: "Auth", title: "Auth" }],
            },
          },
          question_1_custom: {
            type: "string",
            title: "Other",
            description: "Type your own answer to add.",
          },
        },
      },
      "Answer questions",
    );
    expect(form).toBeDefined();
    expect(
      form?.questions.map((q) => [q.id, q.allowCustomAnswer, q.multiSelect, q.required]),
    ).toEqual([
      ["question_0", undefined, undefined, false],
      ["question_1", false, true, undefined],
      ["question_1_custom", undefined, undefined, false],
    ]);
    expect(
      form?.content({
        question_0: "DuckDB",
        question_1: ["Auth"],
        question_1_custom: "SSO",
      }),
    ).toEqual({
      question_0_custom: "DuckDB",
      question_1: ["Auth"],
      question_1_custom: "SSO",
    });

    expect(
      answersFromElicitationContent(
        {
          type: "object",
          properties: {
            question_0: {
              type: "string",
              oneOf: [{ const: "Postgres", title: "Postgres" }],
            },
            question_0_custom: { type: "string" },
          },
        },
        "Choose",
        { question_0_custom: "DuckDB" },
      ),
    ).toEqual({ question_0: "DuckDB" });

    const underscoreOther = parseElicitationForm(
      {
        type: "object",
        properties: {
          q0: { type: "string", enum: ["a", "b"] },
          q0_other: { type: "string" },
          q1: { type: "string", enum: ["x", "y"] },
          q1__other: { type: "string" },
        },
      },
      "Pick",
    );
    expect(underscoreOther?.questions.map((q) => q.id)).toEqual(["q0", "q1"]);
    expect(underscoreOther?.content({ q0: "custom 1", q1: "y" })).toEqual({
      q0_other: "custom 1",
      q1: "y",
    });
  });

  it("returns undefined from content when a required field is missing or invalid", () => {
    const form = parseElicitationForm(
      {
        type: "object",
        properties: {
          retries: { type: "integer" },
          confirm: { type: "boolean" },
          notes: { type: "string" },
        },
        required: ["retries", "confirm"],
      },
      "Configure run",
    );
    expect(form).toBeDefined();
    expect(form?.content({ confirm: "true" })).toBeUndefined();
    expect(form?.content({ retries: "1.5", confirm: "true" })).toBeUndefined();
    expect(form?.content({ retries: "3", confirm: "true" })).toEqual({
      retries: 3,
      confirm: true,
    });
  });

  it("returns undefined for unparseable schemas", () => {
    expect(
      parseElicitationForm(
        {
          type: "object",
          properties: {
            nested: { type: "object", properties: {} },
          },
        },
        "Nested",
      ),
    ).toBeUndefined();
  });
});

describe("withOptionalChoices", () => {
  it("marks optional single-choice fields not required and cancels when required is missing", () => {
    const form = withOptionalChoices(
      {
        questions: [
          {
            id: "mode",
            header: "mode",
            question: "mode",
            options: [{ label: "Fast", description: "Fast", value: "fast" }],
          },
          {
            id: "tier",
            header: "tier",
            question: "tier",
            options: [{ label: "Pro", description: "Pro", value: "pro" }],
          },
        ],
        respond: (answers) => ({ action: "accept", content: { answered: Object.keys(answers) } }),
      },
      {
        type: "object",
        properties: {
          mode: { type: "string" },
          tier: { type: "string" },
        },
        required: ["tier"],
      },
    );
    expect(form.questions.map((q) => [q.id, q.required])).toEqual([
      ["mode", false],
      ["tier", undefined],
    ]);
    expect(form.respond({ mode: "fast" })).toEqual({ action: "cancel" });
    expect(form.respond({ tier: "pro" })).toEqual({
      action: "accept",
      content: { answered: ["tier"] },
    });
  });

  it("asks a title-only question and shows a chosen option by its label", () => {
    // Antigravity puts each question in the field title and answers with the option's const.
    const schema = {
      properties: {
        q1: {
          type: "string",
          title: "Where should the worker live?",
          oneOf: [
            { const: "1", title: "In this repo" },
            { const: "2", title: "In a separate folder" },
          ],
        },
      },
    };
    const form = parseElicitationForm(schema, "The agent has 1 question.");
    expect(form?.questions[0]).toMatchObject({
      header: "Question 1",
      question: "Where should the worker live?",
    });
    expect(answersFromElicitationContent(schema, "The agent has 1 question.", { q1: "2" })).toEqual(
      { q1: "In a separate folder" },
    );
  });
});
