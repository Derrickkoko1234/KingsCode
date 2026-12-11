import { useIsFocused, useLocalSearchParams, useRouter } from "expo-router";
import { useEffect } from "react";
import { useWindowDimensions } from "react-native";

import { ThreadScreen } from "../../../src/ThreadScreen.tsx";
import {
  readThreadSelection,
  threadSplitRoute,
  usesThreadSplit,
} from "../../../src/threadSplit.ts";

/** Keeps the canonical thread URL available for links and phone pushes. */
export default function ThreadRoute() {
  const { environmentId, threadId, sourceProjectId } = useLocalSearchParams<{
    environmentId: string;
    threadId: string;
    sourceProjectId?: string;
  }>();
  const router = useRouter();
  const focused = useIsFocused();
  const wide = usesThreadSplit(useWindowDimensions().width);
  const selection = readThreadSelection(environmentId, threadId);
  const inSplit = wide && selection !== undefined;

  useEffect(() => {
    if (!focused || !inSplit) return;
    // Pop back to the native tabs when this route was pushed. On a cold link, dismissTo
    // replaces the thread with the tabs and passes the selection to the destination list.
    router.dismissTo(threadSplitRoute({ environmentId, threadId }, sourceProjectId), {
      withAnchor: true,
    });
  }, [environmentId, focused, inSplit, router, sourceProjectId, threadId]);

  if (inSplit) return null;
  return <ThreadScreen environmentId={environmentId} threadId={threadId} />;
}
