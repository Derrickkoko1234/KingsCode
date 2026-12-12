// Native pickers, draft controls, and binary transport for the mobile composer.
import {
  downscalableImageMimeType,
  fitImageAttachmentSize,
  isHeicImageFile,
  MAX_COMPRESSIBLE_SOURCE_BYTES,
} from "@t3tools/client-runtime/image-attachment-size";
import { inferImageMimeTypeForUnknownFile } from "@t3tools/client-runtime/state/attachments";
import {
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
} from "@t3tools/contracts";
import { getDocumentAsync, type DocumentPickerAsset } from "expo-document-picker";
import { File, UploadType } from "expo-file-system";
import { ImageManipulator, SaveFormat } from "expo-image-manipulator";
import {
  launchCameraAsync,
  launchImageLibraryAsync,
  requestCameraPermissionsAsync,
  UIImagePickerPreferredAssetRepresentationMode,
  type ImagePickerAsset,
} from "expo-image-picker";
import { SymbolView } from "expo-symbols";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import {
  ActivityIndicator,
  Image,
  Keyboard,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";

import { PickerSheet } from "./PickerSheet.tsx";
import { spacing, useBrowserColors } from "./browserRows.tsx";
import {
  appendComposerAttachments,
  prepareComposerAttachments,
  type AttachmentUploadSession,
  type ComposerAttachmentDraft,
  type ComposerAttachmentOptions,
} from "./composerAttachments.ts";

/** Sources offered by the native attachment menu. */
export type ComposerAttachmentSource = "camera" | "photos" | "files";

type AttachmentAsset = ImagePickerAsset | Pick<DocumentPickerAsset, "uri" | "name" | "mimeType">;

/** Reads the picked file and prepares a provider-compatible representation where needed. */
async function preparePickedAttachment(asset: AttachmentAsset) {
  const file = new File(asset.uri);
  const name = ("name" in asset ? asset.name : asset.fileName) || file.name;
  const type = (asset.mimeType || file.type || "").toLowerCase();
  const original = { uri: asset.uri, name, mimeType: type, sizeBytes: file.size };
  const heic = isHeicImageFile({ name, type });
  const mimeType = heic
    ? "image/jpeg"
    : downscalableImageMimeType(inferImageMimeTypeForUnknownFile({ name, type }) ?? type);
  if (!mimeType || original.sizeBytes > MAX_COMPRESSIBLE_SOURCE_BYTES || original.sizeBytes === 0) {
    return original;
  }
  const size = "width" in asset ? asset : await Image.getSize(asset.uri);
  const resized = fitImageAttachmentSize(size);
  if (!heic && !resized && original.sizeBytes <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
    return original;
  }

  const context = ImageManipulator.manipulate(asset.uri);
  try {
    if (resized) context.resize(resized);
    const image = await context.renderAsync();
    try {
      const prepared = await image.saveAsync({
        format: mimeType === "image/png" ? SaveFormat.PNG : SaveFormat.JPEG,
        compress: 0.85,
      });
      return {
        uri: prepared.uri,
        name: heic ? `${name.replace(/\.[^.]+$/u, "")}.jpg` : name,
        mimeType,
        sizeBytes: new File(prepared.uri).size,
      };
    } finally {
      image.release();
    }
  } finally {
    context.release();
  }
}

/** Prepares native picks and initial shared images using the same draft limits and image conversion. */
export function useComposerAttachments(
  options: ComposerAttachmentOptions = {},
  initialImages?: readonly Pick<DocumentPickerAsset, "uri" | "name" | "mimeType">[],
) {
  const [draft, setDraft] = useState<{
    files: readonly ComposerAttachmentDraft[];
    error: string | undefined;
  }>({ files: [], error: undefined });
  const [isPicking, setIsPicking] = useState(Boolean(initialImages?.length));
  const picking = useRef(false);
  const draftRevision = useRef(0);
  useEffect(
    () => () => {
      draftRevision.current += 1;
    },
    [],
  );

  async function addAttachments(
    loadAssets: (
      remaining: number,
      isCurrent: () => boolean,
    ) => Promise<readonly AttachmentAsset[] | undefined>,
  ) {
    if (picking.current) return;
    const remaining = PROVIDER_SEND_TURN_MAX_ATTACHMENTS - draft.files.length;
    if (remaining <= 0) {
      setDraft((current) => ({
        ...current,
        error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`,
      }));
      return;
    }

    picking.current = true;
    setIsPicking(true);
    setDraft((current) => ({ ...current, error: undefined }));
    const revision = draftRevision.current;
    const isCurrent = () => revision === draftRevision.current;
    try {
      const picked = await loadAssets(remaining, isCurrent);
      if (!picked || !isCurrent()) return;

      const assets: Awaited<ReturnType<typeof preparePickedAttachment>>[] = [];
      let readError: string | undefined;
      // Bound decoding to one full bitmap at a time.
      for (const asset of picked.slice(0, remaining)) {
        if (!isCurrent()) return;
        try {
          assets.push(await preparePickedAttachment(asset));
        } catch {
          readError = "One or more selected attachments could not be read.";
        }
      }
      if (picked.length > remaining) {
        readError ??= `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`;
      }
      if (!isCurrent()) return;
      setDraft((current) => {
        const appended = appendComposerAttachments(current.files, assets, options);
        return { ...appended, error: appended.error ?? readError };
      });
    } catch {
      if (isCurrent()) {
        setDraft((current) => ({ ...current, error: "Could not read the selected attachments." }));
      }
    } finally {
      picking.current = false;
      setIsPicking(false);
    }
  }

  const importSharedImages = useEffectEvent((images: NonNullable<typeof initialImages>) => {
    void addAttachments(async () => images);
  });
  useEffect(() => {
    if (!initialImages?.length) return;
    let mounted = true;
    // Let an initial effect cleanup finish before starting the import in Strict Mode.
    queueMicrotask(() => {
      if (mounted) importSharedImages(initialImages);
    });
    return () => {
      mounted = false;
    };
  }, [initialImages]);

  async function pick(source: ComposerAttachmentSource) {
    await addAttachments(async (remaining, isCurrent) => {
      if (Platform.OS === "ios") {
        // The action callback runs before UIKit finishes dismissing the sheet.
        await new Promise<void>((resolve) => setTimeout(resolve, 350));
      }
      if (!isCurrent()) return;
      if (source === "camera" && !(await requestCameraPermissionsAsync()).granted) {
        if (isCurrent()) {
          setDraft((current) => ({
            ...current,
            error: "Allow camera access in Settings to take a photo.",
          }));
        }
        return;
      }
      if (!isCurrent()) return;
      const result =
        source === "photos"
          ? await launchImageLibraryAsync({
              mediaTypes: ["images"],
              allowsMultipleSelection: true,
              selectionLimit: remaining,
              // Ask iOS for compatible bytes first. Some assets still arrive as HEIC.
              preferredAssetRepresentationMode:
                UIImagePickerPreferredAssetRepresentationMode.Compatible,
            })
          : source === "camera"
            ? await launchCameraAsync({ mediaTypes: ["images"], quality: 0.85 })
            : await getDocumentAsync({ multiple: true, copyToCacheDirectory: true });
      if (!result.canceled) return result.assets;
    });
  }

  function remove(uri: string) {
    setDraft((current) => ({
      files: current.files.filter((file) => file.uri !== uri),
      error: undefined,
    }));
  }

  function clear() {
    draftRevision.current += 1;
    setDraft({ files: [], error: undefined });
  }

  return { ...draft, isPicking, pick, remove, clear };
}

/** Posts local files as binary bodies. Discard a prepared batch only before dispatch begins. */
export function uploadComposerAttachments(
  session: AttachmentUploadSession,
  files: readonly ComposerAttachmentDraft[],
  options?: ComposerAttachmentOptions,
) {
  return prepareComposerAttachments(
    session,
    files,
    async (draft, uploadUrl) => {
      try {
        const file = new File(draft.uri);
        if (file.size !== draft.sizeBytes) throw new Error("The selected file has changed.");
        return await file.upload(uploadUrl, {
          httpMethod: "POST",
          uploadType: UploadType.BINARY_CONTENT,
          headers: { "Content-Type": draft.mimeType },
          sessionType: "foreground",
        });
      } catch {
        // Native transport errors can contain the signed upload URL.
        throw new Error(
          `Could not upload “${draft.name}”. Check the connection or pick the file again.`,
        );
      }
    },
    options,
  );
}

/** Presents Camera, Photos and Files in the shared composer picker. */
export function AttachmentButton({
  onPick,
  isPicking,
  disabled = false,
}: {
  readonly onPick: (source: ComposerAttachmentSource) => void;
  readonly isPicking: boolean;
  readonly disabled?: boolean;
}) {
  const colors = useBrowserColors();
  const unavailable = disabled || isPicking;

  const [open, setOpen] = useState(false);

  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Add attachment"
        accessibilityState={{ disabled: unavailable, busy: isPicking }}
        disabled={unavailable}
        onPress={() => {
          Keyboard.dismiss();
          setOpen(true);
        }}
        style={({ pressed }) => [styles.add, { opacity: disabled || pressed ? 0.5 : 1 }]}
      >
        {isPicking ? (
          <ActivityIndicator size="small" color={colors.accent} />
        ) : (
          <SymbolView
            name={{ ios: "paperclip", android: "attach_file" }}
            size={21}
            tintColor={colors.accent}
          />
        )}
      </Pressable>
      {open && (
        <PickerSheet
          title="Add attachment"
          compact
          sections={[
            {
              options: [
                { id: "camera", title: "Take Photo", icon: "camera", disabled: unavailable },
                { id: "photos", title: "Photo Library", icon: "photo", disabled: unavailable },
                { id: "files", title: "Choose Files", icon: "folder", disabled: unavailable },
              ],
            },
          ]}
          onSelect={(source) => {
            if (source === "camera" || source === "photos" || source === "files") onPick(source);
          }}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

/** Shows local image previews and removable file cards in a horizontal strip. */
export function AttachmentStrip({
  files,
  onRemove,
  disabled = false,
}: {
  readonly files: readonly ComposerAttachmentDraft[];
  readonly onRemove: (uri: string) => void;
  readonly disabled?: boolean;
}) {
  const colors = useBrowserColors();
  if (files.length === 0) return null;

  return (
    <ScrollView horizontal keyboardShouldPersistTaps="handled" contentContainerStyle={styles.strip}>
      {files.map((file) => (
        <View key={file.uri} style={[styles.attachment, { backgroundColor: colors.raised }]}>
          {file.type === "image" ? (
            <Image source={{ uri: file.uri }} style={styles.thumbnail} resizeMode="cover" />
          ) : (
            <SymbolView
              name={{ ios: "doc", android: "description" }}
              size={20}
              tintColor={colors.muted}
            />
          )}
          <Text numberOfLines={1} style={[styles.filename, { color: colors.text }]}>
            {file.name}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Remove ${file.name}`}
            accessibilityState={{ disabled }}
            disabled={disabled}
            onPress={() => onRemove(file.uri)}
            style={({ pressed }) => [styles.remove, { opacity: pressed || disabled ? 0.45 : 1 }]}
          >
            <SymbolView
              name={{ ios: "xmark", android: "close" }}
              size={13}
              tintColor={colors.muted}
            />
          </Pressable>
        </View>
      ))}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  add: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
  strip: { columnGap: spacing.sm, paddingVertical: spacing.xs },
  attachment: {
    minHeight: 48,
    maxWidth: 200,
    borderRadius: 12,
    paddingLeft: spacing.xs,
    flexDirection: "row",
    alignItems: "center",
    columnGap: spacing.sm,
  },
  thumbnail: { height: 40, width: 40, borderRadius: 8 },
  filename: { flexShrink: 1, fontSize: 13 },
  remove: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
});
