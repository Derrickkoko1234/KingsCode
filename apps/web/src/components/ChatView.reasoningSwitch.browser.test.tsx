import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { createMemoryHistory } from "@tanstack/react-router";
import { ProviderInstanceId } from "@t3tools/contracts";
import { DEFAULT_CLIENT_SETTINGS } from "@t3tools/contracts/settings";
import { createModelCapabilities } from "@t3tools/shared/model";
import type * as Context from "effect/Context";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

import { AppRoot } from "~/AppRoot";
import "~/components/ChatView";
import { useComposerDraftStore } from "~/composerDraftStore";
import { __setClientSettingsForTests } from "~/hooks/useSettings";
import { getRouter } from "~/router";
import {
  ENVIRONMENT_ID,
  dispatchedCommands,
  emitShellThreadUpdate,
  installFakeEnvironment,
  threadWithHistory,
  type FakeDriver,
} from "../../test/fakeEnvironment";
import { render } from "../../test/render";

vi.mock("../../../../packages/client-runtime/src/connection/driver.ts", async (importOriginal) => {
  const [actual, { fakeDriver }, Layer] = await Promise.all([
    importOriginal<{ readonly ConnectionDriver: Context.Key<unknown, FakeDriver> }>(),
    import("../../test/fakeEnvironment"),
    import("effect/Layer"),
  ]);
  return { ...actual, layer: Layer.succeed(actual.ConnectionDriver, fakeDriver) };
});

vi.mock(import("~/rpc/requestLatencyState"), async (original) => ({
  ...(await original()),
  trackRpcRequestSent: () => {},
}));

const effort = (currentValue: string) => ({
  id: "reasoningEffort",
  label: "Reasoning effort",
  type: "select" as const,
  currentValue,
  options: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Medium", isDefault: true },
    { id: "high", label: "High" },
  ],
});

const CODEX = ProviderInstanceId.make("codex");
const PROVIDER = {
  instanceId: CODEX,
  driver: "codex",
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-03-17T19:12:28.000Z",
  models: [
    {
      slug: "model-a",
      name: "Model A",
      isCustom: false,
      capabilities: createModelCapabilities({ optionDescriptors: [effort("high")] }),
    },
    {
      slug: "model-b",
      name: "Model B",
      isCustom: false,
      capabilities: createModelCapabilities({ optionDescriptors: [effort("medium")] }),
    },
  ],
};

it("keeps a reasoning level picked after switching models in a started thread", async () => {
  const stored = {
    instanceId: CODEX,
    model: "model-a",
    options: [{ id: "reasoningEffort", value: "high" }],
  };
  const thread = { ...threadWithHistory("thread-reasoning-switch", 1), modelSelection: stored };
  using _environment = installFakeEnvironment([thread], {
    acceptCommands: true,
    providers: [PROVIDER],
  });
  __setClientSettingsForTests({
    ...DEFAULT_CLIENT_SETTINGS,
    onboardingCompletedAt: "2026-01-01T00:00:00.000Z",
  });
  const router = getRouter(
    createMemoryHistory({ initialEntries: [`/${ENVIRONMENT_ID}/${thread.id}`] }),
  );
  await router.load();
  await using _app = await render(<AppRoot router={router} />, { router: false });
  await expect.element(page.getByText("Answer 0 for thread-reasoning-switch.")).toBeVisible();

  const modelSets = () =>
    dispatchedCommands().filter((command) => command.type === "thread.model-selection.set");

  const threadRef = scopeThreadRef(ENVIRONMENT_ID, thread.id);
  const draftReleased = () =>
    useComposerDraftStore.getState().getComposerDraft(threadRef)?.activeProvider == null;

  // Switch models from the docked picker.
  await page.getByRole("button", { name: /Model A/ }).click();
  await page.getByRole("option", { name: /Model B/ }).click();
  await vi.waitFor(() =>
    expect(modelSets().at(-1)).toEqual(
      expect.objectContaining({ modelSelection: { instanceId: "codex", model: "model-b" } }),
    ),
  );
  // The daemon stores only the model, so its thread update comes back without options.
  await emitShellThreadUpdate(thread.id, {
    modelSelection: { instanceId: CODEX, model: "model-b" },
  });

  // The effort column should offer Model B's levels. Pick Low.
  await expect.element(page.getByRole("radio", { name: /^Medium/ })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  await page.getByRole("radio", { name: "Low" }).click();
  await vi.waitFor(() =>
    expect(modelSets().at(-1)).toEqual(
      expect.objectContaining({
        modelSelection: {
          instanceId: "codex",
          model: "model-b",
          options: expect.arrayContaining([{ id: "reasoningEffort", value: "low" }]),
        },
      }),
    ),
  );

  // The composer saves and releases the pick, then the daemon's optionless thread update
  // arrives. The level must stay on Low instead of snapping back to the model default.
  await vi.waitFor(() => expect(draftReleased()).toBe(true));
  await emitShellThreadUpdate(thread.id, {
    modelSelection: { instanceId: CODEX, model: "model-b" },
  });
  await expect.element(page.getByRole("radio", { name: "Low" })).toHaveAttribute(
    "aria-checked",
    "true",
  );

  await userEvent.keyboard("{Escape}");
  await expect.element(page.getByRole("button", { name: /Model B,? Low/ })).toBeInTheDocument();
});
