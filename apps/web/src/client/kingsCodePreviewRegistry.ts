import type {
  PreviewAdjustInput,
  PreviewClearProfileError,
  PreviewClearProfileInput,
  PreviewCloseInput,
  PreviewEvent,
  PreviewInvalidUrlError,
  PreviewListInput,
  PreviewListResult,
  PreviewOpenInput,
  PreviewReportProfilesInput,
  PreviewReportStatusInput,
  PreviewResizeInput,
  PreviewSessionLookupError,
  PreviewSessionSnapshot,
} from "@t3tools/contracts";
import type * as Effect from "effect/Effect";
import type * as Stream from "effect/Stream";

export interface KingsCodePreviewRegistry {
  readonly serverEpoch: string;
  readonly open: (
    input: PreviewOpenInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewInvalidUrlError>;
  readonly resize: (
    input: PreviewResizeInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewSessionLookupError>;
  readonly adjust: (
    input: PreviewAdjustInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewSessionLookupError>;
  readonly close: (input: PreviewCloseInput) => Effect.Effect<void>;
  readonly list: (input: PreviewListInput) => Effect.Effect<PreviewListResult>;
  readonly reportStatus: (
    input: PreviewReportStatusInput,
  ) => Effect.Effect<void, PreviewSessionLookupError>;
  readonly clearProfile: (
    input: PreviewClearProfileInput,
  ) => Effect.Effect<void, PreviewClearProfileError>;
  readonly reportProfiles: (input: PreviewReportProfilesInput) => Effect.Effect<void>;
  readonly subscribeEvents: () => Stream.Stream<PreviewEvent>;
  readonly hasTab: (threadId: string, tabId: string) => boolean;
  readonly dispose: Effect.Effect<void>;
}
