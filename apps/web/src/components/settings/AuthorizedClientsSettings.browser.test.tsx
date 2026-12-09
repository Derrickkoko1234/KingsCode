import {
  AuthClientSession,
  EnvironmentId,
  managedCapabilityDenial,
  type ManagedPolicySummary,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { describe, expect, it, vi } from "vite-plus/test";

import "~/index.css";
import { render } from "../../../test/render";
import { AuthorizedClientsHeaderAction, PairingClientsList } from "./AuthorizedClientsSettings";
import { toDesktopClientSessionRecord } from "./ConnectionsSettings.logic";

const localId = EnvironmentId.make("local");
const serviceId = EnvironmentId.make("service");

const state = vi.hoisted(() => ({
  primaryEnvironmentId: null as string | null,
  policies: new Map<string, unknown>(),
}));

vi.mock(import("../../state/environments"), async (original) => ({
  ...(await original()),
  usePrimaryEnvironmentId: (() => state.primaryEnvironmentId) as never,
}));
vi.mock(import("../../state/entities"), async (original) => ({
  ...(await original()),
  useServerConfigs: (() =>
    new Map(
      [...state.policies].map(([environmentId, managedPolicy]) => [
        environmentId,
        { managedPolicy },
      ]),
    )) as never,
}));
vi.mock(import("../../state/use-atom-command"), async (original) => ({
  ...(await original()),
  useAtomCommand: (() => vi.fn()) as never,
}));

const remoteClientsOff: ManagedPolicySummary = {
  organization: "Example Corp",
  lockedSettings: [],
  limits: { clients: ["desktop"] },
};

function setup(policies: ReadonlyArray<readonly [EnvironmentId, ManagedPolicySummary]>) {
  state.primaryEnvironmentId = localId;
  state.policies = new Map(policies);
}

const renderHeader = (environmentId: EnvironmentId) =>
  render(
    <AuthorizedClientsHeaderAction
      environmentId={environmentId}
      onPairingLinkCreated={() => {}}
      clientSessions={null}
      isRevokingOtherClients={false}
      onRevokeOtherClients={() => {}}
      delegatableScopes={[]}
    />,
  );

describe("AuthorizedClientsHeaderAction", () => {
  const denial = managedCapabilityDenial(remoteClientsOff, "remoteClients")!;

  it("follows the selected service's policy, not the primary's", async () => {
    setup([[serviceId, remoteClientsOff]]);
    await using screen = await renderHeader(serviceId);

    await expect.element(screen.getByRole("group", { name: denial })).toBeVisible();
    await expect.element(screen.getByRole("button", { name: "Create link" })).toBeDisabled();
  });

  it("leaves pairing open on an unmanaged service when the primary is managed", async () => {
    setup([[localId, remoteClientsOff]]);
    await using screen = await renderHeader(serviceId);

    await expect.element(screen.getByRole("button", { name: "Create link" })).toBeEnabled();
    expect(screen.getByRole("group", { name: denial }).query()).toBeNull();
  });
});

describe("PairingClientsList", () => {
  it.each([
    ["mobile-app", "Mobile app"],
    ["mobile-web", "Mobile"],
    [undefined, "Mobile"],
  ] as const)(
    "renders the %s session with the label %s and a phone icon",
    async (surface, label) => {
      const session = Schema.decodeUnknownSync(Schema.toCodecJson(AuthClientSession))({
        sessionId: "paired-phone",
        subject: "client",
        scopes: [],
        method: "bearer-access-token",
        client: { deviceType: "mobile", ...(surface === undefined ? {} : { surface }) },
        issuedAt: "2026-01-01T00:00:00.000Z",
        expiresAt: "2026-01-02T00:00:00.000Z",
        lastConnectedAt: null,
        connected: false,
        current: false,
      });

      await using screen = await render(
        <PairingClientsList
          servedByEnvironment={false}
          endpointUrl={null}
          endpoints={[]}
          defaultEndpointKey={null}
          isLoading={false}
          pairingLinks={[]}
          createdPairingCredentials={new Map()}
          sharedPairingLinkId={null}
          clientSessions={[toDesktopClientSessionRecord(session)]}
          revokingPairingLinkId={null}
          revokingClientSessionId={null}
          onRevokePairingLink={() => {}}
          onRevokeClientSession={() => {}}
          canRevoke={false}
        />,
      );

      await expect.element(screen.getByText(label, { exact: true })).toBeVisible();
      expect(screen.container.querySelector("svg.lucide-smartphone")).not.toBeNull();
    },
  );
});
