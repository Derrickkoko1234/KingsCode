// Follows children that have pending requests and shows their cards in the parent timeline.
import type { ThreadId } from "@t3tools/contracts";
import { useEffect, useState } from "react";
import { Text } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";
import { ThreadResponseCard } from "./threadResponseCard.tsx";
import { buildResponseRows } from "./threadTimeline.ts";
import { MessageText } from "./threadTimelineView.tsx";
import { initialThreadView, watchThread, type ThreadSession } from "./watchThread.ts";

/** Mirrors ChildThreadApprovals using the child's own stream and standard mobile response cards. */
export function ThreadChildResponses({
  threadId,
  title,
  session,
}: {
  readonly threadId: ThreadId;
  readonly title: string;
  readonly session?: ThreadSession;
}) {
  const colors = useBrowserColors();
  const [detail, setDetail] = useState({ view: initialThreadView, session });

  useEffect(() => {
    if (!session) return;
    const watcher = watchThread(session, threadId, initialThreadView.stream, (view) => {
      setDetail({ view, session });
    });
    return watcher.stop;
  }, [session, threadId]);

  const { view } = detail;
  if (view.status === "error" && session === detail.session) {
    return (
      <Text accessibilityRole="alert" style={{ color: colors.muted }}>
        Could not sync requests from {title}.
      </Text>
    );
  }
  const projection = view.stream.projection;
  if (!projection) return null;
  const actionSession = view.status === "live" && session === detail.session ? session : undefined;
  return buildResponseRows(projection).map((row) => (
    <ThreadResponseCard
      key={row.key}
      row={row}
      threadId={threadId}
      session={actionSession}
      sourceTitle={title}
      renderPrompt={(text) => <MessageText text={text} />}
    />
  ));
}
