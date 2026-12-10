// Resolves file routes to a paired project's known root or a thread's worktree.
import type { ProjectEntryKind } from "@t3tools/contracts";
import { projectScriptCwd } from "@t3tools/shared/projectScripts";
import { useRouter } from "expo-router";
import { useRoute, type RouteProp } from "expo-router/react-navigation";
import { ActivityIndicator, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import { browserStyles, ConnectionIndicator, useBrowserColors } from "../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";
import { isRemoteFilePath } from "../../src/remoteFiles.ts";
import { RemoteFilesView } from "../../src/remoteFilesView.tsx";

function isRouteId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value === value.trim();
}

export default function FilesScreen() {
  const router = useRouter();
  // React Navigation already decodes query params. Preserve literal percent escapes in filenames.
  const {
    environmentId,
    projectId,
    threadId,
    path = "",
    kind = "directory",
  } = useRoute<RouteProp<{ Files: Record<string, unknown> }, "Files">>().params ?? {};
  const { environments, connections, isLoading } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = environment ? connections[environment.id] : undefined;
  const shell = connection?.shell;
  const isThread = isRouteId(threadId) && projectId === undefined;
  const isProject = isRouteId(projectId) && threadId === undefined;
  const thread = isThread
    ? (shell?.threads.find(({ id }) => id === threadId) ??
      shell?.archivedThreads.find(({ id }) => id === threadId))
    : undefined;
  const project = shell?.projects.find(
    ({ id }) => id === (isThread ? thread?.projectId : projectId),
  );
  const cwd =
    project &&
    projectScriptCwd({
      project: { cwd: project.workspaceRoot },
      worktreePath: thread?.worktreePath,
    });

  let content;
  if (
    (!isThread && !isProject) ||
    !isRemoteFilePath(path) ||
    (kind !== "directory" && (kind !== "file" || path === ""))
  ) {
    content = (
      <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
        Invalid file or folder path.
      </Text>
    );
  } else if (isLoading) {
    content = (
      <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading workspace" />
    );
  } else if (environment && !shell) {
    content = (
      <View style={browserStyles.empty}>
        <ConnectionIndicator status={connection?.status} />
        <Text style={{ color: colors.muted }}>Connect to this machine to browse files.</Text>
      </View>
    );
  } else if (!environment || !project || !cwd || (isThread && !thread)) {
    content = (
      <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
        Workspace not found.
      </Text>
    );
  } else {
    const getHref = (nextPath: string, nextKind: ProjectEntryKind) => ({
      pathname: "/files/[environmentId]" as const,
      params: {
        environmentId: environment.id,
        ...(isThread ? { threadId } : isProject ? { projectId } : {}),
        ...(nextPath ? { path: nextPath } : {}),
        ...(nextKind === "file" ? { kind: nextKind } : {}),
      },
    });
    return (
      <SafeAreaView
        edges={["bottom", "left", "right"]}
        style={[browserStyles.screen, { backgroundColor: colors.background }]}
      >
        <RemoteFilesView
          key={JSON.stringify([environment.id, cwd, path, kind])}
          rootTitle={thread?.worktreePath ? `${project.title} worktree` : project.title}
          cwd={cwd}
          path={path}
          kind={kind}
          connection={connection}
          openEntry={(nextPath, nextKind) => router.push(getHref(nextPath, nextKind))}
          goUp={() =>
            router.dismissTo(
              getHref(path.slice(0, Math.max(0, path.lastIndexOf("/"))), "directory"),
            )
          }
        />
      </SafeAreaView>
    );
  }
  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, browserStyles.content, { backgroundColor: colors.background }]}
    >
      {content}
    </SafeAreaView>
  );
}
