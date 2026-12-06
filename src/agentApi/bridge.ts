// Actions of the local agent API (src-tauri/src/integrations/agent_api), run inside the window.
//
// Every change goes through the stores and the functions the UI already uses, so it renders live,
// lands in the history as one "Agent: …" step (Cmd+Z) and is saved to the sidecar by the existing
// auto-save. Rust has already checked the request shape and every path; adjustment names and
// ranges are checked here against the schema derived from the defaults (schema.ts).

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { v4 as uuidv4 } from 'uuid';

import { debouncedSave, debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useProcessStore } from '../store/useProcessStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useUIStore } from '../store/useUIStore';
import { withLut } from '../hooks/useEditorActions';
import { Invokes } from '../types/invokes';
import { ImageFlag, ImageFile } from '../types/library';
import { Mask } from '../types/masks';
import { ConflictAction, ExportColorSpace, ExportSettings, Status } from '../types/export';
import { agentContentCredentials } from './contentCredentials';
import type { Preset } from '../types/editor';
import {
  Adjustments,
  COPYABLE_ADJUSTMENT_KEYS,
  DenoiseMethod,
  INITIAL_ADJUSTMENTS,
  INITIAL_MASK_ADJUSTMENTS,
  INITIAL_MASK_CONTAINER,
  MaskContainer,
  MonochromeFilm,
  PasteMode,
  copyableAdjustments,
  pastePatch,
} from '../utils/adjustments';
import { adjustmentsFromMetadata, getDefaultAdjustmentsFor } from '../utils/developDefaults';
import { globalImageCache } from '../utils/ImageLRUCache';
import { createSubMask, hasAiSubMasks, mergeAiMaskResults, stripAiMaskResults } from '../utils/maskUtils';
import { getRelativeWhiteBalance, withRelativeWhiteBalance } from '../utils/whiteBalance';
import ranges from './adjustmentRanges.json';
import { AI_MASK_COMMANDS, AiMaskKind, aiMaskInvokeArgs, classifyAiError, timeLeft } from './aiMasks';
import { FinishedExport, reportExportStatus, trackExport } from './exportStatus';
import { mixAdjustments } from './presetMix';
import {
  PatchError,
  Schema,
  SliderRange,
  applyChanges,
  buildSchema,
  describeChanges,
  getPath,
  readValues,
  validatePatch,
} from './schema';

export class AgentError extends Error {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

/** Handlers that only exist inside App (navigation). */
export interface AgentDeps {
  handleImageSelect: (path: string, openInEditor?: boolean) => void | Promise<void>;
  handleSelectSubfolder: (
    path: string | null,
    isNewRoot?: boolean,
    preloadedImages?: ImageFile[],
    expandParents?: boolean,
    preserveEditor?: boolean,
  ) => Promise<void>;
}

// The shape of every request is validated in Rust (src-tauri/src/integrations/agent_api/routes.rs).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Args = Record<string, any>;

// ------------------------------------------------------------------------------------------------
// Schema

const ENUMS: Record<string, string[]> = {
  toneMapper: ['agx', 'basic'],
  curveMode: ['point', 'parametric'],
  aiDenoiseMethod: Object.values(DenoiseMethod),
  monochromeFilm: Object.values(MonochromeFilm),
  lensCorrectionMode: ['auto', 'manual'],
  lensBlurShape: ['circle', 'hexagon', 'octagon', 'ring'],
  motionBlurType: ['linear', 'zoom', 'spin', 'smooth', 'shutter'],
  motionBlurLayer: ['auto', 'subject', 'panning', 'uniform'],
};

// Structure, geometry and data that have their own routes or tools (masks, LUT, crop…).
const EXCLUDE = [
  'activeTools',
  'masks',
  'aiPatches',
  'crop',
  'aspectRatio',
  'rotation',
  'orientationSteps',
  'flipHorizontal',
  'flipVertical',
  'guidedPerspective',
  'video',
  'whiteBalance',
  'curves',
  'pointCurves',
  'relightLights',
  'showClipping',
  'baselineExposure',
  'lutData',
  'lutPath',
  'lutName',
  'lutSize',
  'lutIsSceneReferred',
  'lensMaker',
  'lensModel',
  'lensBlurDepthMap',
  'relightNormalMap',
  'fogDepthMap',
  'motionBlurDepthMap',
];

const RANGES = ranges as Record<string, SliderRange>;
let schemas: { global: Schema; mask: Schema } | null = null;
const getSchemas = () => {
  schemas ??= {
    global: buildSchema(INITIAL_ADJUSTMENTS as Record<string, unknown>, RANGES, { enums: ENUMS, exclude: EXCLUDE }),
    mask: buildSchema(INITIAL_MASK_ADJUSTMENTS as Record<string, unknown>, RANGES, {
      forMask: true,
      enums: ENUMS,
      exclude: ['activeTools', 'curves', 'pointCurves', 'id'],
    }),
  };
  return schemas;
};

// ------------------------------------------------------------------------------------------------
// Revision: bumps whenever the adjustments object or the open image changes, whoever changed it
// (slider, undo, agent). Reads return it; writes may pass `expectedRevision` to refuse stale edits.

let revision = 0;
let unsubscribeRevision: (() => void) | null = null;
// Final state of the last export: the window resets it to "idle" after 5 s (see exportStatus.ts).
let lastFinishedExport: FinishedExport | null = null;
let unsubscribeExport: (() => void) | null = null;

export const startRevisionTracking = () => {
  unsubscribeRevision?.();
  unsubscribeExport?.();
  unsubscribeRevision = useEditorStore.subscribe((state, prev) => {
    if (state.adjustments !== prev.adjustments || state.selectedImage?.path !== prev.selectedImage?.path) {
      revision += 1;
    }
  });
  unsubscribeExport = useProcessStore.subscribe((state, prev) => {
    lastFinishedExport = trackExport(prev.exportState, state.exportState, lastFinishedExport, Date.now());
  });
  return () => {
    unsubscribeRevision?.();
    unsubscribeRevision = null;
    unsubscribeExport?.();
    unsubscribeExport = null;
  };
};

const checkRevision = (expected: unknown) => {
  if (typeof expected === 'number' && expected !== revision) {
    throw new AgentError(
      'revision_conflict',
      `The photo changed since revision ${expected} (now ${revision}). Read it again before editing.`,
    );
  }
};

// ------------------------------------------------------------------------------------------------
// AI model downloads (the first AI mask downloads its model; the events are emitted by Rust).

const modelDownload: { name: string | null; current: number; total: number; error: string | null } = {
  name: null,
  current: 0,
  total: 0,
  error: null,
};

export const onModelDownload = {
  start: (name: string) => Object.assign(modelDownload, { name, current: 0, total: 0, error: null }),
  progress: (p: { name: string; current: number; total: number }) => Object.assign(modelDownload, p),
  finish: (p: { name: string; error: string | null }) =>
    Object.assign(modelDownload, { name: null, error: p.error ?? null }),
};

// ------------------------------------------------------------------------------------------------
// Helpers

const editor = () => useEditorStore.getState();

const imageState = () => {
  const { selectedImage } = editor();
  if (!selectedImage) return null;
  return {
    path: selectedImage.path,
    state: selectedImage.isReady ? 'ready' : 'loading',
    isReady: selectedImage.isReady,
    isRaw: selectedImage.isRaw,
    width: selectedImage.width,
    height: selectedImage.height,
  };
};

const requireReadyImage = () => {
  const { selectedImage } = editor();
  if (!selectedImage) throw new AgentError('no_image', 'No image is open in the editor. Use select_image first.');
  if (!selectedImage.isReady) {
    throw new AgentError('image_not_ready', 'The image is still loading. Try again in a moment.');
  }
  return selectedImage;
};

const historyInfo = () => {
  const { historyIndex, history, historyLabels } = editor();
  return { index: historyIndex, length: history.length, label: historyLabels[historyIndex] ?? '' };
};

const agentLabel = (text: string) => `Agent: ${text}`.slice(0, 90);

/**
 * One labelled history step, exactly like useEditorActions.setAdjustments(value, label):
 * pending slider edits are committed first, then this change becomes its own entry.
 */
const commit = (label: string, update: (adjustments: Adjustments) => Adjustments) => {
  debouncedSetHistory.flush();
  let changed = false;
  editor().setEditor((state) => {
    const next = update(state.adjustments);
    if (next === state.adjustments || JSON.stringify(next) === JSON.stringify(state.adjustments)) return state;
    changed = true;
    debouncedSetHistory(next, label);
    return {
      adjustments: next,
      ...(state.showOriginal ? { showOriginal: false, previewOverride: null } : {}),
    };
  });
  debouncedSetHistory.flush();
  return changed;
};

const asPatch = (fn: () => ReturnType<typeof validatePatch>) => {
  try {
    return fn();
  } catch (err) {
    if (err instanceof PatchError) throw new AgentError(err.code, err.message);
    throw err;
  }
};

const waitFor = <T>(check: () => T | null | undefined, timeoutMs: number, what: string) =>
  new Promise<T>((resolve, reject) => {
    const first = check();
    if (first) return resolve(first);
    const unsubscribers: Array<() => void> = [];
    const done = () => unsubscribers.forEach((u) => u());
    const test = () => {
      try {
        const value = check();
        if (value) {
          done();
          resolve(value);
        }
      } catch (err) {
        done();
        reject(err);
      }
    };
    unsubscribers.push(useEditorStore.subscribe(test), useLibraryStore.subscribe(test));
    const timer = setTimeout(() => {
      done();
      reject(new AgentError('load_timeout', `Timed out waiting for ${what}.`));
    }, timeoutMs);
    unsubscribers.push(() => clearTimeout(timer));
  });

const dirnameOf = (path: string) => {
  const base = path.split('?vc=')[0];
  const index = Math.max(base.lastIndexOf('/'), base.lastIndexOf('\\'));
  return index > 0 ? base.slice(0, index) : base;
};

const basename = (path: string) => path.split(/[\\/]/).pop() || path;

// ------------------------------------------------------------------------------------------------
// Status, schema, flush

const status = () => {
  const library = useLibraryStore.getState();
  const process = useProcessStore.getState();
  const { exportState } = process;
  return {
    image: imageState(),
    revision,
    library: {
      currentFolder: library.currentFolderPath,
      loading: library.isViewLoading,
      imageCount: library.imageList.length,
      view: useUIStore.getState().activeView,
    },
    history: historyInfo(),
    export: { status: exportState.status, progress: exportState.progress, error: exportState.errorMessage || null },
    ai: {
      activeTasks: Object.keys(process.activeAiTasks).length,
      modelDownload: modelDownload.name ? { ...modelDownload } : null,
      lastModelError: modelDownload.error,
    },
  };
};

const schema = () => {
  const { global, mask } = getSchemas();
  return {
    adjustments: global,
    maskAdjustments: mask,
    notes: [
      'Ranges come from the UI sliders. Absolute values outside them are refused; deltas are clamped.',
      'temperature and tint are relative (-100..100) to the as-shot white balance.',
      'Masks, LUT, presets and crop have their own routes and are not part of this schema.',
    ],
  };
};

/** Commits pending history and writes the open image's sidecar now (awaited), instead of in 300 ms. */
const flushSave = async () => {
  debouncedSetHistory.flush();
  const { selectedImage, adjustments } = editor();
  if (!selectedImage?.isReady) {
    debouncedSave.flush();
    return { saved: false, path: selectedImage?.path ?? null };
  }
  debouncedSave.cancel();
  await invoke(Invokes.SaveMetadataAndUpdateThumbnail, { path: selectedImage.path, adjustments });
  return { saved: true, path: selectedImage.path, revision };
};

// ------------------------------------------------------------------------------------------------
// Library

const insideFolder = (path: string, root: string) =>
  path === root || (path.startsWith(root) && ['/', '\\'].includes(path[root.length] ?? ''));

const openFolder = async (deps: AgentDeps, { folder }: Args, deadline?: number) => {
  const { rootPaths, setLibrary } = useLibraryStore.getState();
  const { appSettings, handleSettingsChange } = useSettingsStore.getState();
  const knownRoot = [...rootPaths, ...(appSettings?.pinnedFolders ?? [])].some((root) => insideFolder(folder, root));

  if (!knownRoot) {
    // Same steps as useAppNavigation.handleOpenFolder, without the dialog.
    const newRootPaths = [...rootPaths, folder];
    setLibrary({ rootPaths: newRootPaths });
    if (appSettings) handleSettingsChange({ ...appSettings, rootFolders: newRootPaths });
    try {
      const tree = await invoke(Invokes.GetFolderTree, {
        path: folder,
        expandedFolders: [folder],
        showImageCounts: appSettings?.enableFolderImageCounts || appSettings?.folderTreeSort?.key === 'imageCount',
      });
      setLibrary({ folderTrees: [...useLibraryStore.getState().folderTrees, tree] });
    } catch (err) {
      console.error('Agent API: folder tree failed', err);
    }
  }
  await deps.handleSelectSubfolder(folder, !knownRoot);
  await waitFor(
    () => {
      const state = useLibraryStore.getState();
      return state.currentFolderPath === folder && !state.isViewLoading ? true : null;
    },
    timeLeft(deadline, 60_000),
    'the folder to load (it keeps loading: check status before retrying)',
  );
  const library = useLibraryStore.getState();
  return { folder, count: library.imageList.length };
};

const openImage = async (deps: AgentDeps, { path }: Args, deadline?: number) => {
  const folder = dirnameOf(path);
  await deps.handleImageSelect(path, true);
  if (useLibraryStore.getState().currentFolderPath !== folder) {
    // Like opening a file from Finder: keep the editor, show the containing folder in the grid.
    await deps.handleSelectSubfolder(folder, false, undefined, true, true);
  }
  await waitFor(
    () => {
      const image = editor().selectedImage;
      if (image && image.path !== path) {
        throw new AgentError('superseded', `Another image (${image.path}) was opened meanwhile.`);
      }
      return image && image.path === path && image.isReady ? true : null;
    },
    timeLeft(deadline, 110_000),
    `${basename(path)} to load (it stays selected and keeps loading: poll status until image.state is "ready")`,
  );
  return { image: imageState(), revision, history: historyInfo() };
};

const USER_TAG_PREFIX = 'user:';

const setMetadata = async ({ paths, rating, flag, colorLabel, addTags, removeTags }: Args) => {
  const pathSet = new Set<string>(paths);
  const { setLibrary } = useLibraryStore.getState();
  const updateImages = (fn: (image: ImageFile) => ImageFile) =>
    setLibrary((state) => ({
      imageList: state.imageList.map((image) => (pathSet.has(image.path) ? fn(image) : image)),
    }));

  if (rating !== undefined) {
    await invoke(Invokes.SetRatingForPaths, { paths, rating });
    // Same store update as useLibraryActions.handleRate (a rating clears a reject flag, like Rust).
    setLibrary((state) => ({
      imageRatings: { ...state.imageRatings, ...Object.fromEntries(paths.map((p: string) => [p, rating])) },
      imageList:
        rating > 0
          ? state.imageList.map((image) =>
              pathSet.has(image.path) && image.flag === ImageFlag.Reject ? { ...image, flag: null } : image,
            )
          : state.imageList,
    }));
  }
  if (flag !== undefined) {
    await invoke(Invokes.SetFlagForPaths, { paths, flag });
    updateImages((image) => ({ ...image, flag }));
  }
  if (colorLabel !== undefined) {
    await invoke(Invokes.SetColorLabelForPaths, { paths, color: colorLabel });
    updateImages((image) => {
      const others = (image.tags || []).filter((tag) => !tag.startsWith('color:'));
      const tags = colorLabel ? [...others, `color:${colorLabel}`] : others;
      return { ...image, tags: tags.length > 0 ? tags : null };
    });
  }
  for (const tag of (addTags ?? []) as string[]) {
    await invoke(Invokes.AddTagForPaths, { paths, tag: `${USER_TAG_PREFIX}${tag}` });
  }
  for (const tag of (removeTags ?? []) as string[]) {
    await invoke(Invokes.RemoveTagForPaths, { paths, tag: `${USER_TAG_PREFIX}${tag}` });
  }
  if (addTags?.length || removeTags?.length) {
    const added = (addTags ?? []).map((t: string) => `${USER_TAG_PREFIX}${t}`);
    const removed = new Set((removeTags ?? []).map((t: string) => `${USER_TAG_PREFIX}${t}`));
    updateImages((image) => {
      const tags = [...new Set([...(image.tags || []), ...added])].filter((t) => !removed.has(t)).sort();
      return { ...image, tags: tags.length > 0 ? tags : null };
    });
  }

  const { imageList, imageRatings } = useLibraryStore.getState();
  return {
    updated: paths.length,
    images: (paths as string[]).map((path) => {
      const image = imageList.find((img) => img.path === path);
      return {
        path,
        inCurrentFolder: Boolean(image),
        rating: imageRatings[path] ?? image?.rating ?? rating ?? null,
        flag: image ? image.flag : (flag ?? null),
        tags: image
          ? (image.tags || []).filter((t) => t.startsWith(USER_TAG_PREFIX)).map((t) => t.slice(USER_TAG_PREFIX.length))
          : null,
      };
    }),
  };
};

// ------------------------------------------------------------------------------------------------
// Adjustments

const lutInfo = (adjustments: Adjustments) =>
  adjustments.lutPath
    ? { path: adjustments.lutPath, name: adjustments.lutName, intensity: adjustments.lutIntensity ?? 100 }
    : null;

const maskSummary = (container: MaskContainer) => ({
  id: container.id,
  name: container.name,
  visible: container.visible,
  invert: container.invert,
  opacity: container.opacity,
  subMasks: container.subMasks.map((sm) => ({
    id: sm.id,
    type: sm.type,
    name: sm.name,
    mode: sm.mode,
    invert: sm.invert,
    hasResult: sm.type.startsWith('ai-') ? Boolean(sm.parameters?.maskDataBase64) : undefined,
    prompt: sm.parameters?.prompt || undefined,
  })),
  adjustments: readValues(getSchemas().mask, container.adjustments, true),
});

const getAdjustments = () => {
  const image = requireReadyImage();
  const { adjustments } = editor();
  const { global } = getSchemas();
  // With a picked (Kelvin) white balance, report temperature/tint as the relative values that
  // set/delta work on (see setAdjustments), not the 0/0 stored next to the Kelvin values.
  const kelvin = adjustments.whiteBalance ?? null;
  const view = kelvin
    ? { ...adjustments, ...getRelativeWhiteBalance(image.asShotWhiteBalance, adjustments) }
    : adjustments;
  return {
    path: image.path,
    revision,
    changed: readValues(global, view, true),
    values: readValues(global, view),
    pickedWhiteBalance: kelvin ? { kelvin: kelvin.temperature, tint: kelvin.tint } : null,
    masks: (adjustments.masks || []).map(maskSummary),
    lut: lutInfo(adjustments),
    history: historyInfo(),
  };
};

const TEMPERATURE_KEYS = ['temperature', 'tint'];

const setAdjustments = ({ set = {}, delta = {}, expectedRevision, label }: Args) => {
  const image = requireReadyImage();
  checkRevision(expectedRevision);
  const before = editor().adjustments;

  // With a picked (Kelvin) white balance the sliders work on values relative to as-shot.
  const usesKelvin = before.whiteBalance && TEMPERATURE_KEYS.some((k) => k in set || k in delta);
  const base = usesKelvin ? { ...before, ...getRelativeWhiteBalance(image.asShotWhiteBalance, before) } : before;
  const { changes, clamped } = asPatch(() => validatePatch(getSchemas().global, base, set, delta));
  const text = label ? String(label) : describeChanges(changes, delta);

  const changed = commit(agentLabel(text), (adjustments) => {
    const next = applyChanges(adjustments, changes);
    return usesKelvin
      ? withRelativeWhiteBalance(next, {
          temperature: (changes.temperature as number) ?? getPath(base, 'temperature'),
          tint: (changes.tint as number) ?? getPath(base, 'tint'),
        })
      : next;
  });

  return {
    path: image.path,
    changed,
    before: Object.fromEntries(Object.keys(changes).map((k) => [k, getPath(base, k)])),
    after: changes,
    clamped,
    revision,
    history: historyInfo(),
  };
};

const resetAdjustments = async ({ expectedRevision }: Args) => {
  const image = requireReadyImage();
  checkRevision(expectedRevision);
  const defaults = await getDefaultAdjustmentsFor(image.path);
  if (editor().selectedImage?.path !== image.path) throw new AgentError('superseded', 'The open image changed.');
  // Unlike the menu reset (which clears the history), this is an undoable step.
  const changed = commit(agentLabel('reset'), () => ({ ...structuredClone(defaults), aiPatches: [] }));
  return { path: image.path, changed, revision, history: historyInfo() };
};

const copyAdjustments = async ({ from, to, keys }: Args) => {
  const open = editor().selectedImage;
  const source: string | undefined = from ?? open?.path;
  if (!source) throw new AgentError('no_image', 'Give "from" or open an image.');
  if (keys) {
    const unknown = (keys as string[]).filter((k) => !COPYABLE_ADJUSTMENT_KEYS.includes(k));
    if (unknown.length) {
      throw new AgentError(
        'unknown_adjustment',
        `Not copyable: ${unknown.join(', ')}. Copyable keys: ${COPYABLE_ADJUSTMENT_KEYS.join(', ')}.`,
      );
    }
  }

  let sourceAdjustments: Adjustments;
  if (open?.path === source && open.isReady) {
    sourceAdjustments = editor().adjustments;
  } else {
    const meta = await invoke<{ adjustments?: unknown }>(Invokes.LoadMetadata, { path: source });
    sourceAdjustments = adjustmentsFromMetadata(meta?.adjustments);
  }
  const defaults = await getDefaultAdjustmentsFor(source).catch(() => null);
  const settings = keys
    ? { mode: PasteMode.Replace, includedAdjustments: keys as string[] }
    : (useSettingsStore.getState().appSettings?.copyPasteSettings ?? undefined);
  const patch = pastePatch(copyableAdjustments(sourceAdjustments), defaults, settings);
  if (Object.keys(patch).length === 0) {
    return { from: source, to, keys: [], note: 'Nothing to copy: the source has no edits in the copied groups.' };
  }

  const targets = (to as string[]).filter((p) => p !== source);
  const editingOpen = open?.isReady && targets.includes(open.path) ? open.path : null;
  const others = targets.filter((p) => p !== editingOpen);
  if (others.length > 0) {
    others.forEach((p) => globalImageCache.delete(p));
    await invoke(Invokes.ApplyAdjustmentsToPaths, { paths: others, adjustments: patch });
  }
  if (editingOpen) {
    commit(agentLabel(`paste from ${basename(source)}`), (adjustments) => ({ ...adjustments, ...patch }));
  }
  return { from: source, to: targets, keys: Object.keys(patch), revision };
};

const undoRedo = (which: 'undo' | 'redo') => {
  requireReadyImage();
  editor()[which]();
  return { revision, history: historyInfo() };
};

const renderInput = () => {
  const image = requireReadyImage();
  debouncedSetHistory.flush();
  return { path: image.path, adjustments: editor().adjustments, revision };
};

// ------------------------------------------------------------------------------------------------
// Masks

const findContainer = (maskId: string) => {
  const container = (editor().adjustments.masks || []).find((m) => m.id === maskId);
  if (!container) throw new AgentError('not_found', `No mask with id "${maskId}". See list_masks.`);
  return container;
};

const AI_KINDS: Record<string, Mask> = {
  sky: Mask.AiSky,
  subject: Mask.AiSubject,
  foreground: Mask.AiForeground,
  text: Mask.AiText,
};

const createAiMask = async (args: Args, deadline?: number) => {
  const image = requireReadyImage();
  checkRevision(args.expectedRevision);
  const kind = args.kind as AiMaskKind;
  const { changes } =
    Object.keys(args.set ?? {}).length || Object.keys(args.delta ?? {}).length
      ? asPatch(() => validatePatch(getSchemas().mask, INITIAL_MASK_ADJUSTMENTS, args.set, args.delta))
      : { changes: {} };

  const subMask = createSubMask(AI_KINDS[kind], image);
  if (kind === 'text') {
    subMask.parameters = { ...subMask.parameters, prompt: args.prompt.trim() };
    subMask.name = args.prompt.trim();
  }
  const container: MaskContainer = {
    ...INITIAL_MASK_CONTAINER,
    id: uuidv4(),
    name: args.name ?? `Agent ${kind}${kind === 'text' ? `: ${args.prompt.trim()}` : ''}`,
    invert: Boolean(args.invert),
    subMasks: [subMask],
    adjustments: applyChanges(structuredClone(INITIAL_MASK_ADJUSTMENTS), changes),
  };

  // Add the mask without a history step; the whole operation becomes one step at the end.
  debouncedSetHistory.flush();
  const before = editor().adjustments;
  editor().setEditor((state) => ({
    adjustments: { ...state.adjustments, masks: [...(state.adjustments.masks || []), container] },
  }));
  const removeMask = () =>
    // Restore the very same object when nothing else changed meanwhile.
    editor().setEditor((state) => {
      const masks = (state.adjustments.masks || []).filter((m) => m.id !== container.id);
      const unchanged = JSON.stringify({ ...state.adjustments, masks }) === JSON.stringify(before);
      return { adjustments: unchanged ? before : { ...state.adjustments, masks } };
    });

  // Same command and arguments as the useAiMasking handler, called here to get the real error.
  const { adjustments } = editor();
  const rotated = (adjustments.orientationSteps || 0) % 2 === 1;
  const w = rotated ? image.height : image.width;
  const h = rotated ? image.width : image.height;
  const rect = args.rect ?? { x: 0, y: 0, width: 1, height: 1 };
  const invokeArgs = aiMaskInvokeArgs(kind, adjustments, image.path, subMask.id, {
    prompt: args.prompt,
    startPoint: { x: rect.x * w, y: rect.y * h },
    endPoint: { x: (rect.x + rect.width) * w, y: (rect.y + rect.height) * h },
  });

  // Cancel the work shortly before the HTTP call times out: a timeout then means "not applied".
  let timedOut = false;
  const budget = timeLeft(deadline, 300_000);
  const timer = setTimeout(() => {
    timedOut = true;
    invoke(Invokes.CancelAiTask, { taskId: subMask.id }).catch(() => undefined);
  }, budget);
  const { registerAiTask, unregisterAiTask } = useProcessStore.getState();
  registerAiTask(subMask.id, kind);
  let parameters: Record<string, unknown> | null = null;
  let failure: string | null = null;
  try {
    const { noResult, ...rest } = await invoke<Record<string, unknown>>(AI_MASK_COMMANDS[kind], invokeArgs);
    parameters = rest;
    if (noResult) failure = String(noResult);
  } catch (err) {
    failure = String(err);
  } finally {
    clearTimeout(timer);
    unregisterAiTask(subMask.id);
  }

  if (timedOut || (deadline && Date.now() > deadline - 1000)) {
    removeMask();
    throw new AgentError(
      'ai_timeout',
      `${kind} mask took longer than ${Math.round(budget / 1000)} s and was cancelled; nothing was changed.${
        modelDownload.name ? ` A model is still downloading (${modelDownload.name}): try again when it is done.` : ''
      }`,
    );
  }
  if (!failure && !parameters?.maskDataBase64) failure = 'The model found nothing to select.';
  if (failure) {
    removeMask();
    const downloading = modelDownload.name ? ` (model download in progress: ${modelDownload.name})` : '';
    throw new AgentError(
      String(failure).includes('cancelled') ? 'ai_failed' : classifyAiError(failure, modelDownload.error),
      `${kind} mask failed: ${failure}${downloading}${modelDownload.error ? ` Last model error: ${modelDownload.error}` : ''}`,
    );
  }

  editor().patchesSentToBackend.delete(subMask.id);
  editor().setEditor((state) => ({
    adjustments: {
      ...state.adjustments,
      masks: (state.adjustments.masks || []).map((m) =>
        m.id !== container.id
          ? m
          : {
              ...m,
              subMasks: m.subMasks.map((sm) =>
                sm.id === subMask.id ? { ...sm, parameters: { ...(sm.parameters || {}), ...parameters } } : sm,
              ),
            },
      ),
    },
  }));
  const now = editor().adjustments;
  if (!(now.masks || []).some((m) => m.id === container.id)) {
    throw new AgentError('superseded', 'The mask was removed in the window meanwhile.');
  }
  editor().pushHistory(
    now,
    agentLabel(`${kind} mask${Object.keys(changes).length ? `, ${describeChanges(changes)}` : ''}`),
  );
  return { maskId: container.id, subMaskId: subMask.id, kind, name: container.name, revision, history: historyInfo() };
};

const listMasks = () => {
  const image = requireReadyImage();
  return { path: image.path, revision, masks: (editor().adjustments.masks || []).map(maskSummary) };
};

const updateMask = ({
  maskId,
  set = {},
  delta = {},
  name,
  invert,
  opacity,
  visible,
  expectedRevision,
  label,
}: Args) => {
  requireReadyImage();
  checkRevision(expectedRevision);
  const container = findContainer(maskId);
  const hasPatch = Object.keys(set).length > 0 || Object.keys(delta).length > 0;
  const { changes } = hasPatch
    ? asPatch(() => validatePatch(getSchemas().mask, container.adjustments, set, delta))
    : { changes: {} as Record<string, unknown> };
  const props = Object.fromEntries(
    Object.entries({ name, invert, opacity, visible }).filter(([, v]) => v !== undefined && v !== null),
  );
  if (!hasPatch && Object.keys(props).length === 0) throw new AgentError('invalid_args', 'Nothing to change.');

  const text = label ?? `mask "${container.name}": ${describeChanges({ ...changes, ...props }, delta)}`;
  const changed = commit(agentLabel(text), (adjustments) => ({
    ...adjustments,
    masks: adjustments.masks.map((m) =>
      m.id === maskId ? { ...m, ...props, adjustments: applyChanges(m.adjustments, changes) } : m,
    ),
  }));
  return { maskId, changed, mask: maskSummary(findContainer(maskId)), revision, history: historyInfo() };
};

const deleteMask = async ({ maskId, expectedRevision }: Args) => {
  requireReadyImage();
  checkRevision(expectedRevision);
  const container = findContainer(maskId);
  const { activeAiTasks } = useProcessStore.getState();
  for (const sm of container.subMasks) {
    if (activeAiTasks[sm.id]) await invoke(Invokes.CancelAiTask, { taskId: sm.id }).catch(() => undefined);
  }
  if (editor().activeMaskContainerId === maskId)
    editor().setEditor({ activeMaskContainerId: null, activeMaskId: null });
  commit(agentLabel(`delete mask "${container.name}"`), (adjustments) => ({
    ...adjustments,
    masks: adjustments.masks.filter((m) => m.id !== maskId),
  }));
  return { deleted: maskId, revision, history: historyInfo() };
};

// ------------------------------------------------------------------------------------------------
// Presets and LUT

type PresetItem = { preset?: Preset; folder?: { children: Preset[] } };

const flattenPresets = (items: PresetItem[]): Preset[] =>
  items.flatMap((item) => (item.preset ? [item.preset] : item.folder ? item.folder.children : []));

// Same patch as PresetsPanel's presetPatch (not exported there): AI mask results are dropped, the
// masks are regenerated by the UI when needed.
const presetPatch = (preset: Preset): Partial<Adjustments> => {
  const presetMasks = preset.adjustments.masks || [];
  return {
    ...preset.adjustments,
    ...(hasAiSubMasks(presetMasks) ? { masks: stripAiMaskResults(presetMasks) } : {}),
  };
};

// Preset at `intensity` % like the Amount slider of the Presets panel (handleIntensityChange):
// the preset's values blended with the photo's develop defaults; masks are the preset's at any
// intensity above 0 and none at 0.
const mixedPresetPatch = async (preset: Preset, intensity: number, path: string): Promise<Partial<Adjustments>> => {
  const { masks: presetMasks, ...presetAdjustments } = preset.adjustments;
  const defaults = await getDefaultAdjustmentsFor(path);
  const mixed = mixAdjustments(presetAdjustments, intensity, defaults, INITIAL_ADJUSTMENTS);
  if (presetMasks !== undefined) {
    mixed.masks = intensity === 0 ? INITIAL_ADJUSTMENTS.masks : presetPatch(preset).masks;
  }
  return mixed;
};

const missingAiResults = (ids: Set<string>) =>
  (editor().adjustments.masks || [])
    .flatMap((m) => m.subMasks)
    .filter((sm) => ids.has(sm.id) && !sm.parameters?.maskDataBase64).length;

/**
 * Same as resolvePresetAiMasks in PresetsPanel.tsx (private there): the preset's masks go to the
 * sidecar, Rust queues AI jobs for the photo and the existing "ai-job-result" listener puts the
 * results into the editor. The agent then waits for them until shortly before its deadline.
 */
const resolvePresetAiMasks = async (presetMasks: MaskContainer[], path: string, deadline?: number) => {
  const ids = new Set(presetMasks.flatMap((m) => m.subMasks).map((sm) => sm.id));
  const noResults: string[] = [];
  const stopListening = await listen<{ path: string; noResults: string[] }>('ai-job-result', (event) => {
    if (event.payload.path === path) noResults.push(...event.payload.noResults);
  });
  try {
    debouncedSave.flush();
    await invoke(Invokes.ApplyAdjustmentsToPaths, { paths: [path], adjustments: { masks: presetMasks } });
    const meta = await invoke<{ adjustments?: { masks?: MaskContainer[] } }>(Invokes.LoadMetadata, { path });
    if (meta?.adjustments?.masks && editor().selectedImage?.path === path) {
      const sidecarMasks = meta.adjustments.masks;
      editor().setEditor((state) => ({
        adjustments: { ...state.adjustments, masks: mergeAiMaskResults(state.adjustments.masks || [], sidecarMasks) },
      }));
    }
    const until = Date.now() + timeLeft(deadline, 120_000);
    while (missingAiResults(ids) > 0 && noResults.length === 0 && Date.now() < until) {
      if (editor().selectedImage?.path !== path) return { state: 'superseded', noResults };
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
    const missing = missingAiResults(ids);
    if (missing === 0) return { state: 'ready', noResults };
    return { state: noResults.length ? 'failed' : 'pending', missing, noResults };
  } finally {
    stopListening();
  }
};

const applyPreset = async ({ id, name, intensity, expectedRevision }: Args, deadline?: number) => {
  const image = requireReadyImage();
  checkRevision(expectedRevision);
  const presets = flattenPresets(await invoke<PresetItem[]>(Invokes.LoadPresets));
  const matches = id
    ? presets.filter((p) => p.id === id)
    : presets.filter((p) => p.name.toLowerCase() === String(name).toLowerCase());
  if (matches.length === 0) throw new AgentError('not_found', `No preset ${id ? `with id ${id}` : `named "${name}"`}.`);
  if (matches.length > 1) {
    throw new AgentError('invalid_args', `${matches.length} presets are named "${name}": pass the id instead.`);
  }
  const preset = matches[0];
  const amount = typeof intensity === 'number' ? intensity : 100;
  const patch = amount === 100 ? presetPatch(preset) : await mixedPresetPatch(preset, amount, image.path);
  // The defaults are read asynchronously: the photo or its adjustments may have changed meanwhile.
  if (amount !== 100) {
    if (editor().selectedImage?.path !== image.path) throw new AgentError('superseded', 'The open image changed.');
    checkRevision(expectedRevision);
  }
  const label = `preset ${preset.name}${amount === 100 ? '' : ` ${amount}%`}`;
  const changed = commit(agentLabel(label), (adjustments) => ({ ...adjustments, ...patch }));
  // AI masks of the preset carry the results of the photo it was made on: regenerate them here.
  const aiMasks = hasAiSubMasks(patch.masks, true)
    ? await resolvePresetAiMasks(preset.adjustments.masks || [], image.path, deadline)
    : null;
  return {
    path: image.path,
    preset: { id: preset.id, name: preset.name },
    intensity: amount,
    changed,
    keys: Object.keys(patch),
    aiMasks,
    aiMasksNeedResults: aiMasks !== null && aiMasks.state !== 'ready',
    revision,
    history: historyInfo(),
  };
};

const applyLut = async ({ path, intensity, expectedRevision }: Args) => {
  const image = requireReadyImage();
  checkRevision(expectedRevision);
  if (path === null) {
    const changed = commit(agentLabel('remove LUT'), (adjustments) => ({
      ...adjustments,
      lutPath: null,
      lutName: null,
      lutData: null,
    }));
    return { path: image.path, changed, lut: null, revision };
  }
  const result = await invoke<{ size: number }>('load_and_parse_lut', { path });
  const builtIns = await invoke<Array<{ path: string; isBuiltIn: boolean }>>('list_luts').catch(() => []);
  const isBuiltIn = builtIns.some((l) => l.path === path && l.isBuiltIn);
  const name = basename(path);
  const changed = commit(
    agentLabel(`LUT ${name}${intensity !== null && intensity !== undefined ? ` ${intensity}%` : ''}`),
    (adjustments) => {
      const next = withLut(adjustments, { path, name, isBuiltIn, size: result.size });
      return intensity !== null && intensity !== undefined ? { ...next, lutIntensity: intensity } : next;
    },
  );
  return { path: image.path, changed, lut: lutInfo(editor().adjustments), revision, history: historyInfo() };
};

// ------------------------------------------------------------------------------------------------
// Export

const exportImages = async (args: Args) => {
  const { exportState, setExportState } = useProcessStore.getState();
  if (exportState.status === Status.Exporting || exportState.status === Status.Cancelling) {
    throw new AgentError('busy', 'An export is already running.');
  }
  const open = editor().selectedImage;
  const paths: string[] = args.paths ?? (open ? [open.path] : []);
  if (paths.length === 0) throw new AgentError('no_image', 'Give "paths" or open an image.');
  if (open && paths.includes(open.path)) await flushSave();

  const exportSettings: ExportSettings = {
    filenameTemplate: null,
    jpegQuality: args.quality,
    tiffBitDepth: 16,
    colorSpace: ExportColorSpace.Srgb,
    hdr: false,
    hdrHeadroom: 2,
    keepMetadata: args.keepMetadata,
    preserveTimestamps: false,
    preserveFolders: false,
    destinationType: 'customFolder',
    subfolder: '',
    resize: args.longEdge ? { mode: 'longEdge', value: args.longEdge, dontEnlarge: true } : null,
    border: null,
    pad: null,
    stripGps: args.stripGps,
    exportMasks: false,
    watermark: null,
    onConflict: args.onConflict as ConflictAction,
    ...agentContentCredentials(args.format),
  };
  const expectedFiles = await Promise.all(
    paths.map(async (p) => {
      const stem = await invoke<string>('resolve_export_file_stem', { path: p, filenameTemplate: null });
      return `${args.folder}/${stem}.${args.format}`;
    }),
  );

  setExportState({
    destination: args.folder,
    isOriginalFolder: false,
    errorMessage: '',
    progress: { current: 0, total: paths.length },
    status: Status.Exporting,
    exportedCount: undefined,
    skippedCount: undefined,
  });
  try {
    await invoke(Invokes.ExportImages, {
      paths,
      outputFolderOrFile: args.folder,
      isExplicitFilePath: false,
      baseOriginFolders: [],
      exportSettings,
      outputFormat: args.format,
      currentEditPath: open?.path ?? null,
      currentEditAdjustments: open ? editor().adjustments : null,
    });
  } catch (err) {
    setExportState({ status: Status.Error, errorMessage: String(err) });
    throw new AgentError('export_failed', String(err));
  }
  return {
    started: true,
    paths,
    folder: args.folder,
    format: args.format,
    expectedFiles,
    contentCredentials: Boolean(exportSettings.contentCredentials),
  };
};

const exportStatus = () => reportExportStatus(useProcessStore.getState().exportState, lastFinishedExport);

const exportCancel = async () => {
  useProcessStore
    .getState()
    .setExportState((current) => (current.status === Status.Exporting ? { status: Status.Cancelling } : {}));
  await invoke(Invokes.CancelExport);
  return exportStatus();
};

// ------------------------------------------------------------------------------------------------

export async function handleAgentRequest(
  deps: AgentDeps,
  action: string,
  args: Args = {},
  /** Epoch ms when Rust gives up waiting: long actions stop (or report) before it. */
  deadline?: number,
): Promise<unknown> {
  switch (action) {
    case 'status':
      return status();
    case 'schema':
      return schema();
    case 'flush':
      return flushSave();
    case 'open_folder':
      return openFolder(deps, args, deadline);
    case 'open_image':
      return openImage(deps, args, deadline);
    case 'set_metadata':
      return setMetadata(args);
    case 'get_adjustments':
      return getAdjustments();
    case 'set_adjustments':
      return setAdjustments(args);
    case 'reset_adjustments':
      return resetAdjustments(args);
    case 'copy_adjustments':
      return copyAdjustments(args);
    case 'undo':
      return undoRedo('undo');
    case 'redo':
      return undoRedo('redo');
    case 'render_input':
      return renderInput();
    case 'list_masks':
      return listMasks();
    case 'create_ai_mask':
      return createAiMask(args, deadline);
    case 'update_mask':
      return updateMask(args);
    case 'delete_mask':
      return deleteMask(args);
    case 'apply_preset':
      return applyPreset(args, deadline);
    case 'apply_lut':
      return applyLut(args);
    case 'export':
      return exportImages(args);
    case 'export_status':
      return exportStatus();
    case 'export_cancel':
      return exportCancel();
    default:
      throw new AgentError('unknown_action', `Unknown action "${action}".`);
  }
}
