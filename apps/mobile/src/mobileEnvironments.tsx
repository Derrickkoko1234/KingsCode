// Shares the saved environments and their live connections across router screens.
import * as Linking from "expo-linking";
import { usePathname, useRootNavigationState, useRouter } from "expo-router";
import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";

import { pairWithDaemon } from "./daemon.ts";
import { loadEnvironments, updateEnvironmentStorage } from "./environmentStorage.ts";
import { isPairingLink, type PairingInput } from "./routes.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";
import { watchEnvironment, type ConnectionSnapshot } from "./watchEnvironment.ts";

interface MobileEnvironments {
  readonly environments: readonly SavedEnvironment[];
  readonly connections: Readonly<Record<string, ConnectionSnapshot | undefined>>;
  readonly isLoading: boolean;
  readonly storageError: string | null;
  readonly incomingPairingUrl: string | null;
  readonly clearIncomingPairingUrl: () => void;
  readonly pair: (input: PairingInput) => Promise<void>;
  readonly forget: (id: string) => Promise<void>;
  readonly refresh: () => Promise<void>;
}

const MobileEnvironmentsContext = createContext<MobileEnvironments | null>(null);

/** Exposes the environment list, connection snapshots and pairing actions to screens. */
export function useMobileEnvironments(): MobileEnvironments {
  const value = useContext(MobileEnvironmentsContext);
  if (value === null) throw new Error("MobileEnvironmentsProvider is missing.");
  return value;
}

/** Loads metadata once and owns connections for the lifetime of the app layout. */
export function MobileEnvironmentsProvider({ children }: { readonly children: ReactNode }) {
  const [environments, setEnvironments] = useState<readonly SavedEnvironment[]>([]);
  const [connections, setConnections] = useState<MobileEnvironments["connections"]>({});
  const [isLoading, setIsLoading] = useState(true);
  const [storageError, setStorageError] = useState<string | null>(null);
  const [incomingPairingUrl, setIncomingPairingUrl] = useState<string | null>(null);
  const isUpdating = useRef(false);
  const currentEnvironments = useRef<readonly SavedEnvironment[]>([]);
  const watchers = useRef(new Map<string, ReturnType<typeof watchEnvironment>>()).current;
  const router = useRouter();
  const pathname = usePathname();
  const navigationKey = useRootNavigationState()?.key;

  useEffect(() => {
    let isMounted = true;
    void loadEnvironments().then(
      (saved) => {
        if (!isMounted) return;
        currentEnvironments.current = saved;
        setEnvironments(saved);
        setIsLoading(false);
      },
      () => {
        if (!isMounted) return;
        setStorageError("Could not load saved environments.");
        setIsLoading(false);
      },
    );
    return () => {
      isMounted = false;
    };
  }, []);

  useEffect(() => {
    let shouldReadInitialUrl = true;
    const receiveLink = (url: string | null) => {
      if (url && isPairingLink(url)) setIncomingPairingUrl(url);
    };
    const subscription = Linking.addEventListener("url", ({ url }) => {
      shouldReadInitialUrl = false;
      receiveLink(url);
    });
    const cachedUrl = Linking.getLinkingURL();
    if (cachedUrl) receiveLink(cachedUrl);
    else {
      void Linking.getInitialURL()
        .then((url) => {
          if (shouldReadInitialUrl) receiveLink(url);
        })
        .catch(() => {});
    }
    return () => {
      shouldReadInitialUrl = false;
      subscription.remove();
    };
  }, []);

  const clearIncomingPairingUrl = useCallback(() => setIncomingPairingUrl(null), []);

  useEffect(() => {
    if (navigationKey && incomingPairingUrl && pathname !== "/pair") router.navigate("/pair");
  }, [navigationKey, incomingPairingUrl, pathname, router]);

  function beginUpdate() {
    if (isLoading || storageError)
      throw new Error(storageError ?? "Saved environments are still loading.");
    if (isUpdating.current) throw new Error("Another environment update is in progress.");
    isUpdating.current = true;
  }

  async function save(id: string, credential: string | null, next: readonly SavedEnvironment[]) {
    await updateEnvironmentStorage(id, credential, next);
    currentEnvironments.current = next;
    setEnvironments(next);
  }

  async function pair(input: PairingInput) {
    beginUpdate();
    try {
      const { environment, credential } = await pairWithDaemon(input);
      const previous = currentEnvironments.current;
      const next = previous.some(({ id }) => id === environment.id)
        ? previous.map((entry) => (entry.id === environment.id ? environment : entry))
        : [...previous, environment];
      try {
        await save(environment.id, credential, next);
      } catch {
        throw new Error("Could not save the machine. Get a new pairing code and try again.");
      }
    } finally {
      isUpdating.current = false;
    }
  }

  async function forget(id: string) {
    beginUpdate();
    try {
      await save(
        id,
        null,
        currentEnvironments.current.filter((entry) => entry.id !== id),
      );
      setConnections((previous) => {
        const next = { ...previous };
        delete next[id];
        return next;
      });
    } finally {
      isUpdating.current = false;
    }
  }

  const reportConnection = useCallback((id: string, snapshot: ConnectionSnapshot) => {
    if (!currentEnvironments.current.some((entry) => entry.id === id)) return;
    setConnections((previous) => ({ ...previous, [id]: snapshot }));
  }, []);

  async function refresh() {
    await Promise.all(Array.from(watchers.values(), (watcher) => watcher.refresh()));
  }

  return (
    <MobileEnvironmentsContext.Provider
      value={{
        environments,
        connections,
        isLoading,
        storageError,
        incomingPairingUrl,
        clearIncomingPairingUrl,
        pair,
        forget,
        refresh,
      }}
    >
      {children}
      {environments.map((environment) => (
        <EnvironmentConnection
          key={environment.id}
          environment={environment}
          report={reportConnection}
          watchers={watchers}
        />
      ))}
    </MobileEnvironmentsContext.Provider>
  );
}

function EnvironmentConnection({
  environment,
  report,
  watchers,
}: {
  readonly environment: SavedEnvironment;
  readonly report: (id: string, snapshot: ConnectionSnapshot) => void;
  readonly watchers: Map<string, ReturnType<typeof watchEnvironment>>;
}) {
  useEffect(() => {
    const watcher = watchEnvironment(environment, (snapshot) => report(environment.id, snapshot));
    watchers.set(environment.id, watcher);
    return () => {
      watchers.delete(environment.id);
      watcher.stop();
    };
  }, [environment, report, watchers]);
  return null;
}
