// MCP tools of the RapidRAW Agent server: one tool per agent API capability.
// Every edit happens live in the RapidRAW window and is one undoable history step ("Agent: …").

import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import type { CallToolResult } from '@modelcontextprotocol/sdk/types.js';
import { z } from 'zod';

import { AgentClient, ApiError, Json } from './client.js';

const AI_TIMEOUT = 320_000;
const OPEN_TIMEOUT = 130_000;
const EXPORT_TIMEOUT = 630_000;

// ------------------------------------------------------------------------------------------------
// Shared schemas

const path = z.string().min(1).describe('Absolute path of a photo');
const paths = z.array(path).min(1).max(500);
const revision = z
  .number()
  .int()
  .nonnegative()
  .optional()
  .describe(
    'Revision from the last read. If the photo changed since (e.g. the user moved a slider), the edit is refused.',
  );
const values = z
  .record(z.string(), z.union([z.number(), z.boolean(), z.string()]))
  .describe(
    'Absolute values by adjustment name, e.g. {"exposure": 0.3, "hsl.blues.saturation": -20}. Names and ranges: get_adjustment_schema.',
  );
const deltas = z
  .record(z.string(), z.number())
  .describe('Relative changes, e.g. {"contrast": 10}. The result is clamped to the slider range.');

// ------------------------------------------------------------------------------------------------
// Results

const text = (data: unknown): CallToolResult => ({
  content: [{ type: 'text', text: typeof data === 'string' ? data : JSON.stringify(data, null, 1) }],
});

const HINTS: Record<string, string> = {
  revision_conflict: 'Call get_adjustments for the current state and revision, then decide again.',
  frontend_timeout:
    'The window did not answer. The change may or may not have been applied: call rapidraw_status before retrying.',
  client_timeout: 'Call rapidraw_status and check the photo before retrying: never replay an edit blindly.',
  not_running: 'Ask the user to start "RapidRAW VF" (or the "RapidRAW Agent" test build) with RAPIDRAW_AGENT_API=1.',
  no_image: 'Open a photo with select_image first.',
  image_not_ready: 'The photo is loading: wait a moment and retry.',
  unknown_adjustment: 'Check names with get_adjustment_schema.',
  export_folder_not_allowed: 'Export only inside the allowed roots listed by rapidraw_status (agentApi.exportRoots).',
  path_not_allowed:
    'Only photos and folders inside agentApi.libraryRoots (see rapidraw_status) can be used. Do not try other paths; ask the user if a folder is missing.',
  metadata_locked:
    'GPS and serial numbers stay out of exports; only the user can change this. Retry without strip_gps.',
  ai_unavailable:
    'An AI model may be downloading or missing: check rapidraw_status (ai.modelDownload) and retry later.',
  ai_timeout:
    'The mask was cancelled and nothing changed. If ai.modelDownload in rapidraw_status shows a download, retry when it ends.',
  load_timeout: 'Still loading in the window: poll rapidraw_status until it is ready instead of repeating the call.',
};

const failure = (err: unknown): CallToolResult => {
  if (err instanceof ApiError) {
    const hint = HINTS[err.code];
    return {
      isError: true,
      content: [{ type: 'text', text: `${err.code}: ${err.message}${hint ? `\nHint: ${hint}` : ''}` }],
    };
  }
  return { isError: true, content: [{ type: 'text', text: `error: ${(err as Error).message ?? String(err)}` }] };
};

const run = async (fn: () => Promise<CallToolResult | unknown>): Promise<CallToolResult> => {
  try {
    const result = await fn();
    return result && typeof result === 'object' && 'content' in result ? (result as CallToolResult) : text(result);
  } catch (err) {
    return failure(err);
  }
};

/** Drops undefined fields and renames snake_case tool arguments to the API's camelCase. */
const body = (fields: Record<string, unknown>) =>
  Object.fromEntries(Object.entries(fields).filter(([, v]) => v !== undefined));

const READ = { readOnlyHint: true, openWorldHint: false } as const;
const EDIT = { readOnlyHint: false, destructiveHint: false, openWorldHint: false } as const;
/** Writes that cannot be undone in the window (sidecars of other photos, files on disk). */
const DESTRUCTIVE = { ...EDIT, destructiveHint: true } as const;

// ------------------------------------------------------------------------------------------------

export const TOOL_NAMES = [
  'rapidraw_status',
  'get_adjustment_schema',
  'save_now',
  'open_folder',
  'list_images',
  'select_image',
  'set_image_metadata',
  'get_adjustments',
  'set_adjustments',
  'reset_adjustments',
  'copy_adjustments',
  'undo',
  'redo',
  'render_preview',
  'list_masks',
  'create_ai_mask',
  'update_mask',
  'delete_mask',
  'list_presets',
  'apply_preset',
  'list_luts',
  'apply_lut',
  'export_images',
  'export_status',
  'cancel_export',
] as const;

export function registerTools(server: McpServer, api: AgentClient) {
  server.registerTool(
    'rapidraw_status',
    {
      title: 'RapidRAW status',
      description:
        'Is RapidRAW running and reachable; open folder; open photo and whether it is loading or ready; revision; history; export and AI model state; allowed export folders.',
      inputSchema: {},
      annotations: READ,
    },
    () => run(() => api.get('/v1/status')),
  );

  server.registerTool(
    'get_adjustment_schema',
    {
      title: 'Adjustment names and ranges',
      description:
        'Writable adjustment names with kind, default and slider range, for the photo and for masks. Use "filter" to keep the answer short (e.g. "hsl", "vignette").',
      inputSchema: {
        filter: z.string().optional().describe('Only names containing this text (case-insensitive)'),
        for_masks: z.boolean().optional().describe('Schema of mask adjustments instead of global ones'),
      },
      annotations: READ,
    },
    ({ filter, for_masks }) =>
      run(async () => {
        const schema = await api.get('/v1/schema');
        const fields: Record<string, unknown> = for_masks ? schema.maskAdjustments : schema.adjustments;
        const needle = filter?.toLowerCase();
        const picked = needle
          ? Object.fromEntries(Object.entries(fields).filter(([k]) => k.toLowerCase().includes(needle)))
          : fields;
        return { notes: schema.notes, count: Object.keys(picked).length, adjustments: picked };
      }),
  );

  server.registerTool(
    'save_now',
    {
      title: 'Save the open photo now',
      description:
        "Writes the open photo's edits to its .rrdata sidecar immediately (normally saved ~0.3 s after each change). Export does this by itself.",
      inputSchema: {},
      annotations: EDIT,
    },
    () => run(() => api.post('/v1/flush')),
  );

  server.registerTool(
    'open_folder',
    {
      title: 'Open a folder in the library',
      description:
        'Shows a folder in the RapidRAW library grid (adds it as a root if needed) and waits until it is listed.',
      inputSchema: { folder: z.string().min(1).describe('Absolute folder path') },
      annotations: EDIT,
    },
    ({ folder }) => run(() => api.post('/v1/library/open', { folder }, 70_000)),
  );

  server.registerTool(
    'list_images',
    {
      title: 'List photos',
      description:
        'Photos of a folder (default: the folder open in the library) with rating, flag, color label, user tags and whether they have edits.',
      inputSchema: {
        folder: z.string().optional().describe('Absolute folder path; default: the open folder'),
        min_rating: z.number().int().min(0).max(5).optional(),
        flag: z.enum(['pick', 'reject', 'none']).optional(),
        edited: z.boolean().optional(),
      },
      annotations: READ,
    },
    ({ folder, min_rating, flag, edited }) =>
      run(async () => {
        const result = await api.post('/v1/library/images', body({ folder }));
        const images = (result.images as Array<Record<string, Json>>).filter(
          (img) =>
            (min_rating === undefined || img.rating >= min_rating) &&
            (flag === undefined || (flag === 'none' ? img.flag === null : img.flag === flag)) &&
            (edited === undefined || img.edited === edited),
        );
        return { folder: result.folder, total: result.count, shown: images.length, images };
      }),
  );

  server.registerTool(
    'select_image',
    {
      title: 'Open a photo in the editor',
      description:
        'Opens a photo in the editor (and its folder in the grid) and waits until it is fully loaded. Returns its size and revision.',
      inputSchema: { path },
      annotations: EDIT,
    },
    ({ path }) => run(() => api.post('/v1/library/select', { path }, OPEN_TIMEOUT)),
  );

  server.registerTool(
    'set_image_metadata',
    {
      title: 'Rate, flag, label and tag photos',
      description:
        'Sets rating, pick/reject flag, color label and user tags on one or more photos; the grid updates live.',
      inputSchema: {
        paths,
        rating: z.number().int().min(0).max(5).optional().describe('0 clears the rating'),
        flag: z.enum(['pick', 'reject', 'none']).optional(),
        color_label: z.enum(['red', 'yellow', 'green', 'blue', 'purple', 'none']).optional(),
        add_tags: z.array(z.string()).max(32).optional(),
        remove_tags: z.array(z.string()).max(32).optional(),
      },
      annotations: DESTRUCTIVE,
    },
    ({ paths, rating, flag, color_label, add_tags, remove_tags }) =>
      run(() =>
        api.post(
          '/v1/library/metadata',
          body({
            paths,
            rating,
            flag: flag === undefined ? undefined : flag === 'none' ? null : flag,
            colorLabel: color_label === undefined ? undefined : color_label === 'none' ? null : color_label,
            addTags: add_tags,
            removeTags: remove_tags,
          }),
        ),
      ),
  );

  server.registerTool(
    'get_adjustments',
    {
      title: 'Read adjustments',
      description:
        'Adjustments of the open photo that differ from the defaults, its masks, LUT, history and revision. Set all=true for every value.',
      inputSchema: { all: z.boolean().optional() },
      annotations: READ,
    },
    ({ all }) =>
      run(async () => {
        const result = await api.get('/v1/adjustments');
        if (!all) delete result.values;
        return result;
      }),
  );

  server.registerTool(
    'set_adjustments',
    {
      title: 'Change adjustments',
      description:
        'Changes one or more global adjustments of the open photo in one undoable step, live in the window. Use "set" for absolute values and "delta" for relative ones. temperature/tint are relative (-100..100).',
      inputSchema: {
        set: values.optional(),
        delta: deltas.optional(),
        expected_revision: revision,
        label: z.string().max(80).optional().describe('Short history label, e.g. "warmer, more contrast"'),
      },
      annotations: EDIT,
    },
    ({ set, delta, expected_revision, label }) =>
      run(() => api.post('/v1/adjustments', body({ set, delta, expectedRevision: expected_revision, label }))),
  );

  server.registerTool(
    'reset_adjustments',
    {
      title: 'Reset adjustments',
      description: 'Resets the open photo to its default development (masks and crop included), as one undoable step.',
      inputSchema: { expected_revision: revision },
      annotations: DESTRUCTIVE,
    },
    ({ expected_revision }) =>
      run(() => api.post('/v1/adjustments/reset', body({ expectedRevision: expected_revision }))),
  );

  server.registerTool(
    'copy_adjustments',
    {
      title: 'Copy adjustments to other photos',
      description:
        'Copies the edits of one photo (default: the open one) to other photos, like Copy/Paste settings. Masks, crop and AI patches follow the app\'s copy settings unless "keys" lists what to copy.',
      inputSchema: {
        from: path.optional(),
        to: paths,
        keys: z.array(z.string()).optional().describe('Only these adjustment keys (top-level names)'),
      },
      annotations: DESTRUCTIVE,
    },
    ({ from, to, keys }) => run(() => api.post('/v1/adjustments/copy', body({ from, to, keys }), 70_000)),
  );

  server.registerTool(
    'undo',
    {
      title: 'Undo',
      description: "Undoes the last step in the open photo's history.",
      inputSchema: {},
      annotations: EDIT,
    },
    () => run(() => api.post('/v1/undo')),
  );

  server.registerTool(
    'redo',
    {
      title: 'Redo',
      description: "Redoes the next step in the open photo's history.",
      inputSchema: {},
      annotations: EDIT,
    },
    () => run(() => api.post('/v1/redo')),
  );

  server.registerTool(
    'render_preview',
    {
      title: 'Look at the photo',
      description:
        'Rendered JPEG of the open photo with its current edits (or of another photo with its saved edits). Look at it after each group of edits.',
      inputSchema: {
        path: path.optional().describe('Another photo; default: the open one'),
        max_size: z.number().int().min(64).max(4096).optional().describe('Long edge in pixels, default 1600'),
        quality: z.number().int().min(30).max(100).optional().describe('JPEG quality, default 85'),
      },
      annotations: READ,
    },
    ({ path, max_size, quality }) =>
      run(async () => {
        const preview = await api.preview(body({ path, maxSize: max_size, quality }));
        return {
          content: [
            { type: 'image', data: preview.bytes.toString('base64'), mimeType: 'image/jpeg' },
            { type: 'text', text: `${preview.path ?? 'preview'} — ${preview.width}×${preview.height}` },
          ],
        } satisfies CallToolResult;
      }),
  );

  server.registerTool(
    'list_masks',
    {
      title: 'List masks',
      description: 'Masks of the open photo with their ids, sub-masks and the adjustments inside each mask.',
      inputSchema: {},
      annotations: READ,
    },
    () => run(() => api.get('/v1/masks')),
  );

  server.registerTool(
    'create_ai_mask',
    {
      title: 'Create an AI mask',
      description:
        "Creates a mask with RapidRAW's AI (sky, subject, foreground or a text prompt) and optionally sets adjustments inside it, as one undoable step. Can take a while; the first use may download the model.",
      inputSchema: {
        kind: z.enum(['sky', 'subject', 'foreground', 'text']),
        prompt: z.string().max(200).optional().describe('For kind=text: what to select, e.g. "the red car"'),
        rect: z
          .object({
            x: z.number().min(0).max(1),
            y: z.number().min(0).max(1),
            width: z.number().min(0).max(1),
            height: z.number().min(0).max(1),
          })
          .optional()
          .describe('For kind=subject: box around the subject, as fractions of the image (default: whole image)'),
        name: z.string().max(64).optional(),
        invert: z.boolean().optional().describe('Select everything except the detected area'),
        set: values.optional().describe('Mask adjustments, e.g. {"exposure": -0.5}'),
        delta: deltas.optional(),
        expected_revision: revision,
      },
      annotations: EDIT,
    },
    ({ kind, prompt, rect, name, invert, set, delta, expected_revision }) =>
      run(() =>
        api.post(
          '/v1/masks/ai',
          body({ kind, prompt, rect, name, invert, set, delta, expectedRevision: expected_revision }),
          AI_TIMEOUT,
        ),
      ),
  );

  server.registerTool(
    'update_mask',
    {
      title: 'Change a mask',
      description:
        'Changes the adjustments inside a mask, or its name, inversion, opacity or visibility, as one undoable step.',
      inputSchema: {
        mask_id: z.string().min(1),
        set: values.optional(),
        delta: deltas.optional(),
        name: z.string().max(64).optional(),
        invert: z.boolean().optional(),
        opacity: z.number().min(0).max(100).optional(),
        visible: z.boolean().optional(),
        expected_revision: revision,
      },
      annotations: EDIT,
    },
    ({ mask_id, set, delta, name, invert, opacity, visible, expected_revision }) =>
      run(() =>
        api.post(
          '/v1/masks/update',
          body({ maskId: mask_id, set, delta, name, invert, opacity, visible, expectedRevision: expected_revision }),
        ),
      ),
  );

  server.registerTool(
    'delete_mask',
    {
      title: 'Delete a mask',
      description: 'Deletes a mask from the open photo (undoable).',
      inputSchema: { mask_id: z.string().min(1), expected_revision: revision },
      annotations: DESTRUCTIVE,
    },
    ({ mask_id, expected_revision }) =>
      run(() => api.post('/v1/masks/delete', body({ maskId: mask_id, expectedRevision: expected_revision }))),
  );

  server.registerTool(
    'list_presets',
    {
      title: 'List presets',
      description: 'Presets saved in RapidRAW (id, name, folder, keys they change).',
      inputSchema: {},
      annotations: READ,
    },
    () => run(() => api.get('/v1/presets')),
  );

  server.registerTool(
    'apply_preset',
    {
      title: 'Apply a preset',
      description:
        'Applies a preset to the open photo by id or exact name, as one undoable step. "intensity" works like the Amount slider of the Presets panel: the preset blended with the photo\'s defaults (50 = half way, 150 = stronger than the preset). AI masks in the preset are regenerated for this photo; "aiMasks.state" says ready, pending (still computing: check list_masks later) or failed.',
      inputSchema: {
        id: z.string().optional(),
        name: z.string().optional(),
        intensity: z.number().min(0).max(200).optional().describe('Percent, 0-200, default 100'),
        expected_revision: revision,
      },
      annotations: EDIT,
    },
    ({ id, name, intensity, expected_revision }) =>
      run(() =>
        api.post('/v1/presets/apply', body({ id, name, intensity, expectedRevision: expected_revision }), AI_TIMEOUT),
      ),
  );

  server.registerTool(
    'list_luts',
    {
      title: 'List LUTs',
      description: 'LUTs known to RapidRAW (built-in film LUTs and imported ones).',
      inputSchema: {},
      annotations: READ,
    },
    () => run(() => api.get('/v1/luts')),
  );

  server.registerTool(
    'apply_lut',
    {
      title: 'Apply a LUT',
      description: 'Applies a LUT file (.cube, .3dl or HALD image) to the open photo, or removes it with path=null.',
      inputSchema: {
        path: z.string().min(1).nullable().describe('Absolute LUT path, or null to remove the LUT'),
        intensity: z.number().min(0).max(100).optional().describe('Percent, default 100'),
        expected_revision: revision,
      },
      annotations: EDIT,
    },
    ({ path, intensity, expected_revision }) =>
      run(() => api.post('/v1/lut/apply', body({ path, intensity, expectedRevision: expected_revision }))),
  );

  server.registerTool(
    'export_images',
    {
      title: 'Export photos',
      description:
        'Exports photos (default: the open one) with their current edits into a folder inside the allowed export roots. Waits for the end by default and returns the file names.',
      inputSchema: {
        folder: z.string().min(1).describe('Absolute output folder, inside agentApi.exportRoots (see rapidraw_status)'),
        paths: paths.optional(),
        format: z.enum(['jpeg', 'png', 'tiff', 'webp', 'jxl', 'avif']).optional().describe('Default jpeg'),
        quality: z.number().int().min(1).max(100).optional().describe('Default 90'),
        long_edge: z.number().int().min(16).max(30000).optional().describe('Resize the long edge (never enlarges)'),
        keep_metadata: z.boolean().optional().describe('Default true'),
        strip_gps: z
          .boolean()
          .optional()
          .describe(
            'Leave out: GPS and camera/lens serial numbers are removed unless the user allowed them (agentApi.exportStripsGps). false is refused.',
          ),
        on_conflict: z.enum(['unique', 'overwrite', 'skip']).optional().describe('Default unique (never overwrites)'),
        wait: z.boolean().optional().describe('Wait until the export ends (default true)'),
      },
      annotations: DESTRUCTIVE,
    },
    (args) =>
      run(() =>
        api.post(
          '/v1/export',
          body({
            folder: args.folder,
            paths: args.paths,
            format: args.format,
            quality: args.quality,
            longEdge: args.long_edge,
            keepMetadata: args.keep_metadata,
            stripGps: args.strip_gps,
            onConflict: args.on_conflict,
            wait: args.wait ?? true,
          }),
          EXPORT_TIMEOUT,
        ),
      ),
  );

  server.registerTool(
    'export_status',
    {
      title: 'Export status',
      description: 'State and progress of the current or last export.',
      inputSchema: {},
      annotations: READ,
    },
    () => run(() => api.get('/v1/export/status')),
  );

  server.registerTool(
    'cancel_export',
    { title: 'Cancel export', description: 'Cancels the running export.', inputSchema: {}, annotations: EDIT },
    () => run(() => api.post('/v1/export/cancel')),
  );
}
