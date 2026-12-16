import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowUp,
  ChevronUp,
  Download,
  Eye,
  EyeOff,
  FileText,
  Folder,
  FolderPlus,
  Fullscreen,
  HardDrive,
  KeyRound,
  Keyboard,
  Loader2,
  Maximize2,
  Minimize2,
  RefreshCw,
  Settings2,
  ShieldCheck,
  Shrink,
  Star,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { api, errorText } from "../lib/api";
import {
  addPlace,
  placeLabel,
  readPlaces,
  removePlace,
  samePath,
  type SavedPlace,
} from "../lib/places";
import { readRememberedDisplay, rememberDisplay } from "../lib/displayPrefs";
import { Switch } from "../components/Switch";
import {
  PRESETS,
  formatAppVersion,
  formatRate,
  formatResolution,
  presetId,
  remoteDisplayLabel,
  type ConnectInfo,
  type PresetId,
  type RemoteDisplay,
} from "../lib/types";

interface ViewerStats {
  width: number;
  height: number;
  inputEnabled: boolean;
  /** The host is showing the Winlogon/UAC secure desktop. */
  secure: boolean;
  fps: number;
  kbps: number;
  captureMs: number;
  encodeMs: number;
}

/** "Adaptive" adapts between the fixed presets; the rest map straight to PRESETS. */
type QualityChoice = PresetId | "auto";

interface RemoteFileEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
}

interface FileTransfer {
  id: number;
  name: string;
  direction: "up" | "down";
  total: number;
  done: number;
  state: "active" | "done" | "error";
  error?: string;
  savePath?: string;
}

/** 48 KiB upload chunks, matching the host's transfer buffer. */
const FILE_CHUNK = 48 * 1024;

function joinRemote(dir: string, name: string): string {
  return `${dir.replace(/[\\/]+$/, "")}\\${name}`;
}

function parentPath(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  if (/^[A-Za-z]:$/.test(trimmed)) return `${trimmed}\\`;
  const index = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  if (index < 0) return trimmed;
  const parent = trimmed.slice(0, index);
  return parent.length === 2 && parent.endsWith(":")
    ? `${parent}\\`
    : parent || trimmed;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const block = 0x8000;
  for (let index = 0; index < bytes.length; index += block) {
    binary += String.fromCharCode(...bytes.subarray(index, index + block));
  }
  return btoa(binary);
}

function formatFileSize(size: number): string {
  if (size < 1024) return `${size} B`;
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KB`;
  if (size < 1024 * 1024 * 1024) return `${(size / (1024 * 1024)).toFixed(1)} MB`;
  return `${(size / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatFileDate(ms: number): string {
  if (!ms) return "";
  const date = new Date(ms);
  return `${date.toLocaleDateString()} ${date.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  })}`;
}

const PRESET_ORDER: PresetId[] = ["speed", "balanced", "quality"];

/** Frame pipeline health the Adaptive preset reacts to. */
interface AutoStats {
  /** Frames that arrived since the last check. */
  received: number;
  /** Frames superseded before they could be decoded. */
  dropped: number;
  /** Smoothed time to decode and draw one frame, in milliseconds. */
  decodeMs: number;
  lastChange: number;
}

/** Hold a touch this long without moving to send a right click instead. */
const LONG_PRESS_MS = 500;
/** Movement (in canvas pixels) before a touch counts as a drag, not a tap. */
const DRAG_THRESHOLD_PX = 6;

const MOUSE_BUTTONS: Record<number, string> = {
  0: "left",
  1: "middle",
  2: "right",
  3: "back",
  4: "forward",
};

type StickyModifier = "ctrl" | "shift" | "alt" | "meta";

const STICKY_MODIFIERS: Array<{
  id: StickyModifier;
  label: string;
  code: string;
  key: string;
}> = [
  { id: "ctrl", label: "Ctrl", code: "ControlLeft", key: "Control" },
  { id: "shift", label: "Shift", code: "ShiftLeft", key: "Shift" },
  { id: "alt", label: "Alt", code: "AltLeft", key: "Alt" },
  { id: "meta", label: "Win", code: "MetaLeft", key: "Meta" },
];

const EMPTY_STICKY_MODS: Record<StickyModifier, boolean> = {
  ctrl: false,
  shift: false,
  alt: false,
  meta: false,
};

const KEYBOARD_LETTERS = [
  ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
  ["a", "s", "d", "f", "g", "h", "j", "k", "l"],
  ["z", "x", "c", "v", "b", "n", "m"],
];

const KEYBOARD_SYMBOLS = [
  ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
  ["-", "_", "=", "+", "/", "\\", "(", ")", ":", ";"],
  ["@", "#", "$", "%", "&", "*", "!", "?", "\"", "'"],
];

const SHIFTED_CHARS: Record<string, string> = {
  "`": "~",
  "1": "!",
  "2": "@",
  "3": "#",
  "4": "$",
  "5": "%",
  "6": "^",
  "7": "&",
  "8": "*",
  "9": "(",
  "0": ")",
  "-": "_",
  "=": "+",
  "[": "{",
  "]": "}",
  "\\": "|",
  ";": ":",
  "'": "\"",
  ",": "<",
  ".": ">",
  "/": "?",
};

const SHIFTED_BASE: Record<string, string> = Object.fromEntries(
  Object.entries(SHIFTED_CHARS).map(([base, shifted]) => [shifted, base]),
);

const PUNCTUATION_CODES: Record<string, string> = {
  "-": "Minus",
  "_": "Minus",
  "=": "Equal",
  "+": "Equal",
  "[": "BracketLeft",
  "{": "BracketLeft",
  "]": "BracketRight",
  "}": "BracketRight",
  "\\": "Backslash",
  "|": "Backslash",
  ";": "Semicolon",
  ":": "Semicolon",
  "'": "Quote",
  "\"": "Quote",
  "`": "Backquote",
  "~": "Backquote",
  ",": "Comma",
  "<": "Comma",
  ".": "Period",
  ">": "Period",
  "/": "Slash",
  "?": "Slash",
  "!": "Digit1",
  "@": "Digit2",
  "#": "Digit3",
  "$": "Digit4",
  "%": "Digit5",
  "^": "Digit6",
  "&": "Digit7",
  "*": "Digit8",
  "(": "Digit9",
  ")": "Digit0",
};

function keyInfoForChar(ch: string): { code: string; key: string } {
  const base = SHIFTED_BASE[ch] ?? ch;
  if (base >= "a" && base <= "z") {
    return { code: `Key${base.toUpperCase()}`, key: ch };
  }
  if (base >= "A" && base <= "Z") {
    return { code: `Key${base.toUpperCase()}`, key: ch };
  }
  if (base >= "0" && base <= "9") {
    return { code: `Digit${base}`, key: ch };
  }
  if (base === " ") return { code: "Space", key: " " };
  return { code: PUNCTUATION_CODES[base] ?? "", key: ch };
}

/** Dirty-region frames start with this fixed-size header. */
const FRAME_MAGIC = 0x52444631;
const FRAME_HEADER_LEN = 18;
/** Hardware H.264 frames start with this header. */
const VIDEO_MAGIC = 0x52445631;
const VIDEO_HEADER_LEN = 16;
/** Bound the crop backlog so a slow decoder can never grow latency forever. */
const MAX_PENDING_FRAMES = 24;

export function ViewerPage({
  session,
  onClose,
  active = true,
  reconnecting = false,
  viewOnly = false,
  onViewOnlyChange,
  mobile = false,
}: {
  session: ConnectInfo;
  onClose: () => void;
  active?: boolean;
  reconnecting?: boolean;
  /** Local viewer mode that suppresses all mouse and keyboard input. */
  viewOnly?: boolean;
  onViewOnlyChange?: (viewOnly: boolean) => void;
  /** Touch controls for the Android viewer. */
  mobile?: boolean;
}) {
  const [phase, setPhase] = useState<"connecting" | "live">("connecting");
  const [hostname, setHostname] = useState(session.hostname);
  const [stats, setStats] = useState<ViewerStats>({
    width: session.width,
    height: session.height,
    inputEnabled: session.inputEnabled,
    secure: false,
    fps: 0,
    kbps: 0,
    captureMs: 0,
    encodeMs: 0,
  });
  const [latency, setLatency] = useState<number | null>(null);
  const [cursorOverlay, setCursorOverlay] = useState(false);
  const [cursorShape, setCursorShape] = useState("default");
  const [focused, setFocused] = useState(false);
  const [frameReady, setFrameReady] = useState(false);
  const [ended, setEnded] = useState<string | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [quality, setQuality] = useState<QualityChoice>("auto");
  const [autoPreset, setAutoPreset] = useState<PresetId>(presetId(session.preset));
  const [secureLogin, setSecureLogin] = useState(false);
  const [sasSupported, setSasSupported] = useState(false);
  const [signInOpen, setSignInOpen] = useState(false);
  const [loginUser, setLoginUser] = useState("");
  const [loginPassword, setLoginPassword] = useState("");
  const [showLoginPassword, setShowLoginPassword] = useState(false);
  const [rememberLogin, setRememberLogin] = useState(true);
  const [loginStatus, setLoginStatus] = useState<string | null>(null);
  const [hasSavedCredentials, setHasSavedCredentials] = useState(false);
  const [videoCodec, setVideoCodec] = useState("");
  const [displays, setDisplays] = useState<RemoteDisplay[]>([]);
  const [selectedDisplay, setSelectedDisplay] = useState<number | null>(null);
  const [stickyModifiers, setStickyModifiers] =
    useState<Record<StickyModifier, boolean>>(EMPTY_STICKY_MODS);
  const [mobileKeyboardOpen, setMobileKeyboardOpen] = useState(false);
  const [mobileSymbols, setMobileSymbols] = useState(false);
  const [zoomPercent, setZoomPercent] = useState(100);
  const [filesOpen, setFilesOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [filesPath, setFilesPath] = useState("");
  const [filesHome, setFilesHome] = useState("");
  const [filesDrives, setFilesDrives] = useState<string[]>([]);
  const [filesEntries, setFilesEntries] = useState<RemoteFileEntry[]>([]);
  const [filesError, setFilesError] = useState<string | null>(null);
  const [savedPlaces, setSavedPlaces] = useState<SavedPlace[]>(() =>
    readPlaces(session.hostId),
  );
  const [fileTransfers, setFileTransfers] = useState<FileTransfer[]>([]);

  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const aliveRef = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active;
  const filesPathRef = useRef("");
  filesPathRef.current = filesPath;
  const fileTransfersRef = useRef<FileTransfer[]>([]);
  fileTransfersRef.current = fileTransfers;
  const fileStartedRef = useRef<Set<number>>(new Set());
  const fileWriteChainRef = useRef<Promise<void>>(Promise.resolve());
  const fileInputRef = useRef<HTMLInputElement>(null);
  const fileTransferSeq = useRef(Date.now());
  const clipboardEnabledRef = useRef(false);
  const lastLocalClipboardRef = useRef<string | null>(null);
  const clipboardBusyRef = useRef(false);
  const endedRef = useRef(false);
  const frameReadyRef = useRef(false);
  const pendingFramesRef = useRef<Blob[]>([]);
  const partialModeRef = useRef(false);
  const decodingRef = useRef(false);
  const videoDecoderRef = useRef<VideoDecoder | null>(null);
  const videoModeRef = useRef(false);
  const videoGenerationRef = useRef(0);
  // Whether this session already restored the remembered display, so a host
  // that reverts a failed switch does not make the viewer retry in a loop.
  const displayRestoredRef = useRef(false);
  // Ask for hardware H.264 only when this webview exposes WebCodecs; the host
  // falls back to JPEG when it has no encoder.
  const videoRequestedRef = useRef(typeof VideoDecoder !== "undefined");
  const awaitingKeyframeRef = useRef(true);
  const lastVideoPtsRef = useRef(0);
  const lastRawPtsRef = useRef(0);
  const videoChainRef = useRef<Promise<void>>(Promise.resolve());
  const videoStatsRef = useRef({ rx: 0, dec: 0, out: 0, skip: 0, back: 0 });
  const renderChainRef = useRef<Promise<void>>(Promise.resolve());
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const pointerRafRef = useRef<number | null>(null);
  const pressedKeysRef = useRef(new Map<string, { key: string }>());
  const pressedButtonsRef = useRef(new Set<string>());
  // Touch contact that is currently held down, so a drag keeps the same button
  // and a long press can be upgraded to a right click in place.
  const touchRef = useRef<{
    id: number;
    start: { x: number; y: number };
    point: { x: number; y: number };
    moved: boolean;
    pressed: boolean;
    timer: number | null;
    button: string;
  } | null>(null);
  const twoTouchRef = useRef<{
    startDistance: number;
    startMid: { x: number; y: number };
    lastMid: { x: number; y: number };
    startZoom: number;
    mode: "undecided" | "zoom" | "pan" | "scroll";
  } | null>(null);
  const stickyModifiersRef = useRef<Record<StickyModifier, boolean>>(EMPTY_STICKY_MODS);
  const baseCanvasRef = useRef({ width: 0, height: 0 });
  const viewportRef = useRef({ zoom: 1, panX: 0, panY: 0 });
  const inputAllowedRef = useRef(false);
  const viewOnlyRef = useRef(viewOnly);
  const autoPresetRef = useRef<PresetId>(presetId(session.preset));
  const qualityRef = useRef<QualityChoice>("auto");
  qualityRef.current = quality;
  // Highest rung Adaptive may climb back to after it has had to step down for
  // host-side speed. Prevents a step-up/step-down oscillation every 15 s.
  const autoCeilingRef = useRef(PRESET_ORDER.length - 1);
  const hostFpsRef = useRef(0);
  const savedLoginRef = useRef(false);
  const wasSecureRef = useRef(false);
  const secureRef = useRef(false);
  const autoSignInPendingRef = useRef(false);
  const autoStatsRef = useRef<AutoStats>({
    received: 0,
    dropped: 0,
    decodeMs: 0,
    lastChange: 0,
  });
  const canvasLayoutRef = useRef({ stageWidth: 0, stageHeight: 0, width: 0, height: 0 });

  const inputAllowed =
    phase === "live" && !ended && !reconnecting && stats.inputEnabled && !viewOnly;
  inputAllowedRef.current = inputAllowed;
  viewOnlyRef.current = viewOnly;

  const sendJson = useCallback((payload: unknown) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
    }
  }, []);

  const requestFileList = useCallback(
    (path: string) => {
      setFilesError(null);
      sendJson({ t: "file_list", path });
    },
    [sendJson],
  );

  const addFileTransfer = useCallback((transfer: FileTransfer) => {
    const next = [...fileTransfersRef.current, transfer];
    fileTransfersRef.current = next;
    setFileTransfers(next);
  }, []);

  const updateFileTransfer = useCallback(
    (id: number, patch: Partial<FileTransfer>) => {
      const next = fileTransfersRef.current.map((transfer) =>
        transfer.id === id ? { ...transfer, ...patch } : transfer,
      );
      fileTransfersRef.current = next;
      setFileTransfers(next);
    },
    [],
  );

  const openFiles = useCallback(() => {
    setFilesOpen(true);
    setFilesError(null);
    sendJson({ t: "file_list", path: filesPathRef.current });
  }, [sendJson]);

  const nextFileTransfer = useCallback(() => {
    fileTransferSeq.current += 1;
    return fileTransferSeq.current;
  }, []);

  const uploadFiles = useCallback(
    async (picked: File[]) => {
      const directory = filesPathRef.current;
      for (const file of picked) {
        const id = nextFileTransfer();
        addFileTransfer({
          id,
          name: file.name,
          direction: "up",
          total: file.size,
          done: 0,
          state: "active",
        });
        sendJson({
          t: "file_upload_start",
          transferId: id,
          path: joinRemote(directory, file.name),
          size: file.size,
          overwrite: true,
        });
        let offset = 0;
        while (offset < file.size && aliveRef.current) {
          const buffer = await file.slice(offset, offset + FILE_CHUNK).arrayBuffer();
          const data = bytesToBase64(new Uint8Array(buffer));
          sendJson({ t: "file_chunk", transferId: id, data });
          offset += buffer.byteLength;
          updateFileTransfer(id, { done: offset });
          await new Promise((resolve) => window.setTimeout(resolve, 1));
        }
        sendJson({ t: "file_upload_done", transferId: id });
      }
      requestFileList(filesPathRef.current);
    },
    [addFileTransfer, nextFileTransfer, requestFileList, sendJson, updateFileTransfer],
  );

  const downloadFile = useCallback(
    async (entry: RemoteFileEntry) => {
      const savePath = await api.pickSavePath(entry.name).catch(() => null);
      if (!savePath) return;
      const id = nextFileTransfer();
      fileStartedRef.current.delete(id);
      addFileTransfer({
        id,
        name: entry.name,
        direction: "down",
        total: entry.size,
        done: 0,
        state: "active",
        savePath,
      });
      sendJson({ t: "file_download", transferId: id, path: entry.path });
    },
    [addFileTransfer, nextFileTransfer, sendJson],
  );

  const deleteFile = useCallback(
    (entry: RemoteFileEntry) => {
      if (!window.confirm(`Delete ${entry.name}?`)) return;
      sendJson({ t: "file_delete", path: entry.path });
    },
    [sendJson],
  );

  const makeFolder = useCallback(() => {
    const name = window.prompt("New folder name");
    if (!name) return;
    sendJson({ t: "file_mkdir", path: joinRemote(filesPathRef.current, name) });
  }, [sendJson]);

  const currentPlaceSaved = savedPlaces.some((place) =>
    samePath(place.path, filesPath),
  );

  const toggleSavedPlace = useCallback(() => {
    const path = filesPathRef.current;
    if (!path) return;
    const alreadySaved = readPlaces(session.hostId).some((place) =>
      samePath(place.path, path),
    );
    setSavedPlaces(
      alreadySaved
        ? removePlace(session.hostId, path)
        : addPlace(session.hostId, path),
    );
  }, [session.hostId]);

  const forgetPlace = useCallback(
    (path: string) => setSavedPlaces(removePlace(session.hostId, path)),
    [session.hostId],
  );

  const lastVideoLogRef = useRef(0);
  /**
   * Surfaces viewer-side failures in the host log. Repeated per-frame issues
   * are rate-limited so a struggling decoder does not flood the log.
   */
  const reportVideoIssue = useCallback(
    (message: string, force = false) => {
      const now = performance.now();
      if (!force && now - lastVideoLogRef.current < 5000) return;
      lastVideoLogRef.current = now;
      sendJson({ t: "viewer_log", message });
    },
    [sendJson],
  );

  /** Pushes the local clipboard text to the host when it changes. */
  const syncLocalClipboard = useCallback(async () => {
    if (
      !clipboardEnabledRef.current ||
      !activeRef.current ||
      viewOnlyRef.current ||
      clipboardBusyRef.current
    ) {
      return;
    }
    clipboardBusyRef.current = true;
    try {
      const text = await api.readClipboard();
      if (text === null || text === lastLocalClipboardRef.current) return;
      if (text.length > 512 * 1024) return;
      lastLocalClipboardRef.current = text;
      sendJson({ t: "clipboard", text });
    } catch {
      // The system clipboard can be locked by another process; try next tick.
    } finally {
      clipboardBusyRef.current = false;
    }
  }, [sendJson]);

  /** Reads the clipboard now and sends it, bypassing the poll's busy guard. */
  const syncLocalClipboardNow = useCallback(async () => {
    if (!clipboardEnabledRef.current || !activeRef.current || viewOnlyRef.current) return;
    try {
      const text = await api.readClipboard();
      if (text === null || text.length > 512 * 1024) return;
      // An explicit paste always wins: the clipboard may have been set before
      // the session started, so it would otherwise look unchanged.
      lastLocalClipboardRef.current = text;
      sendJson({ t: "clipboard", text });
    } catch {
      // The system clipboard can be locked by another process.
    }
  }, [sendJson]);

  const sendPresetStart = useCallback(
    (next: PresetId, video: boolean) => {
      const preset = PRESETS[next];
      sendJson({
        t: "start",
        fps: preset.fps,
        quality: preset.quality,
        maxWidth: preset.maxWidth,
        name: "",
        cursor: true,
        partial: true,
        video,
      });
    },
    [sendJson],
  );

  /** Ask the host to re-tune the encoder for one of the fixed presets. */
  const applyPreset = useCallback(
    (next: PresetId) => {
      sendPresetStart(next, videoRequestedRef.current);
    },
    [sendPresetStart],
  );

  /** Ask the host to switch which display (or all displays) the session shows. */
  const selectDisplay = useCallback(
    (index: number) => {
      setSelectedDisplay(index);
      rememberDisplay(session.hostId, index);
      sendJson({ t: "select_display", index });
    },
    [sendJson, session.hostId],
  );

  const releaseStickyModifiers = useCallback(() => {
    const current = stickyModifiersRef.current;
    if (!current.ctrl && !current.alt && !current.shift && !current.meta) return;
    const mods = { ...current };
    for (const modifier of STICKY_MODIFIERS) {
      if (!current[modifier.id]) continue;
      sendJson({
        t: "key",
        code: modifier.code,
        key: modifier.key,
        down: false,
        mods,
        repeat: false,
      });
    }
    stickyModifiersRef.current = EMPTY_STICKY_MODS;
    setStickyModifiers(EMPTY_STICKY_MODS);
  }, [sendJson]);

  const toggleStickyModifier = useCallback(
    (id: StickyModifier) => {
      if (!inputAllowedRef.current) return;
      const modifier = STICKY_MODIFIERS.find((item) => item.id === id);
      if (!modifier) return;
      const current = stickyModifiersRef.current;
      const active = !current[id];
      const next = { ...current, [id]: active };
      const mods = { ...current, [id]: active };
      stickyModifiersRef.current = next;
      setStickyModifiers(next);
      sendJson({
        t: "key",
        code: modifier.code,
        key: modifier.key,
        down: active,
        mods,
        repeat: false,
      });
    },
    [sendJson],
  );

  const releaseRemoteInput = useCallback(() => {
    releaseStickyModifiers();
    for (const [code, info] of pressedKeysRef.current) {
      sendJson({
        t: "key",
        code,
        key: info.key,
        down: false,
        mods: { ctrl: false, alt: false, shift: false, meta: false },
        repeat: false,
      });
    }
    pressedKeysRef.current.clear();
    const pointer = lastPointerRef.current ?? { x: 0.5, y: 0.5 };
    for (const button of pressedButtonsRef.current) {
      sendJson({ t: "button", button, down: false, ...pointer });
    }
    pressedButtonsRef.current.clear();
  }, [releaseStickyModifiers, sendJson]);

  /** Applies the local pinch-zoom/pan transform and clamps the pan to the stage. */
  const applyViewportTransform = useCallback(() => {
    const stage = stageRef.current;
    const canvas = canvasRef.current;
    if (!stage || !canvas) return;
    const view = viewportRef.current;
    const base = baseCanvasRef.current;
    if (view.zoom <= 1.001) {
      view.zoom = 1;
      view.panX = 0;
      view.panY = 0;
      canvas.style.transform = "";
      return;
    }
    const maxPanX = Math.max(
      0,
      (base.width * view.zoom - stage.clientWidth) / 2,
    );
    const maxPanY = Math.max(
      0,
      (base.height * view.zoom - stage.clientHeight) / 2,
    );
    view.panX = Math.max(-maxPanX, Math.min(maxPanX, view.panX));
    view.panY = Math.max(-maxPanY, Math.min(maxPanY, view.panY));
    canvas.style.transform = `translate(${view.panX}px, ${view.panY}px) scale(${view.zoom})`;
  }, []);

  const resetViewport = useCallback(() => {
    viewportRef.current = { zoom: 1, panX: 0, panY: 0 };
    setZoomPercent(100);
    applyViewportTransform();
  }, [applyViewportTransform]);

  // Size the canvas to the largest rectangle with the stream's aspect ratio
  // that fits the stage. A stream narrower than the window (the Speed preset
  // caps capture width) would otherwise sit at its intrinsic size in the
  // middle of the stage. This is done in JavaScript instead of `object-fit`
  // so the element box stays equal to the bitmap, which is what pointer
  // mapping divides by.
  const fitCanvas = useCallback(() => {
    const stage = stageRef.current;
    const canvas = canvasRef.current;
    if (!stage || !canvas || !frameReadyRef.current) return;
    const stageWidth = stage.clientWidth;
    const stageHeight = stage.clientHeight;
    const width = canvas.width;
    const height = canvas.height;
    if (stageWidth <= 0 || stageHeight <= 0 || width <= 0 || height <= 0) return;

    const last = canvasLayoutRef.current;
    if (
      last.stageWidth === stageWidth &&
      last.stageHeight === stageHeight &&
      last.width === width &&
      last.height === height
    ) {
      applyViewportTransform();
      return;
    }
    canvasLayoutRef.current = { stageWidth, stageHeight, width, height };

    const scale = Math.min(stageWidth / width, stageHeight / height);
    const fittedWidth = Math.max(1, Math.round(width * scale));
    const fittedHeight = Math.max(1, Math.round(height * scale));
    baseCanvasRef.current = { width: fittedWidth, height: fittedHeight };
    canvas.style.width = `${fittedWidth}px`;
    canvas.style.height = `${fittedHeight}px`;
    applyViewportTransform();
  }, [applyViewportTransform]);

  const stopVideoDecoder = useCallback(() => {
    const decoder = videoDecoderRef.current;
    videoDecoderRef.current = null;
    videoModeRef.current = false;
    awaitingKeyframeRef.current = true;
    if (decoder && decoder.state !== "closed") {
      try {
        decoder.close();
      } catch {
        // The decoder is already torn down.
      }
    }
  }, []);

  /** The decoder cannot continue; ask the host for JPEG crops again. */
  const sendJpegFallback = useCallback(() => {
    videoRequestedRef.current = false;
    stopVideoDecoder();
    setVideoCodec("");
    const next =
      qualityRef.current === "auto" ? autoPresetRef.current : qualityRef.current;
    sendPresetStart(next, false);
  }, [sendPresetStart, stopVideoDecoder]);

  const startVideoDecoder = useCallback(
    (codec: string) => {
      stopVideoDecoder();
      if (typeof VideoDecoder === "undefined") {
        reportVideoIssue("WebCodecs VideoDecoder is unavailable", true);
        sendJpegFallback();
        return;
      }
      try {
        const decoder = new VideoDecoder({
          output: (frame) => {
            videoStatsRef.current.out += 1;
            const width = frame.displayWidth;
            const height = frame.displayHeight;
            // Copy the decoded pixels into a CPU buffer and write them with
            // putImageData. Both the VideoFrame and an ImageBitmap made from it
            // can still reference the decoder's GPU texture; if the decoder
            // recycles that texture before the browser composites the canvas,
            // the picture shears for a few frames. A CPU copy removes that race.
            renderChainRef.current = renderChainRef.current
              .then(async () => {
                if (!aliveRef.current) {
                  frame.close();
                  return;
                }
                const pixels = new Uint8ClampedArray(width * height * 4);
                await frame.copyTo(pixels, { format: "RGBA" });
                frame.close();
                const canvas = canvasRef.current;
                if (!canvas || !aliveRef.current) return;
                if (canvas.width !== width) canvas.width = width;
                if (canvas.height !== height) canvas.height = height;
                const context = canvas.getContext("2d", {
                  alpha: false,
                  willReadFrequently: true,
                });
                context?.putImageData(new ImageData(pixels, width, height), 0, 0);
                if (!frameReadyRef.current) {
                  frameReadyRef.current = true;
                  setFrameReady(true);
                }
                fitCanvas();
              })
              .catch(() => {
                try {
                  frame.close();
                } catch {
                  // The decoder already released it.
                }
              });
          },
          error: (error) => {
            reportVideoIssue(
              `H.264 decoder error: ${error instanceof Error ? error.message : String(error)}`,
              true,
            );
            sendJpegFallback();
          },
        });
        decoder.configure({
          codec,
          optimizeForLatency: true,
          hardwareAcceleration: "prefer-hardware",
        });
        videoDecoderRef.current = decoder;
        videoModeRef.current = true;
        awaitingKeyframeRef.current = true;
        lastVideoPtsRef.current = 0;
        lastRawPtsRef.current = 0;
        reportVideoIssue("H.264 decoder started", true);
        setVideoCodec(codec);
      } catch (error) {
        reportVideoIssue(
          `H.264 decoder setup failed for ${codec}: ${
            error instanceof Error ? error.message : String(error)
          }`,
          true,
        );
        sendJpegFallback();
      }
    },
    [fitCanvas, reportVideoIssue, sendJpegFallback, stopVideoDecoder],
  );

  const drawFullFrame = useCallback((bitmap: ImageBitmap) => {
    const canvas = canvasRef.current;
    if (!canvas || !aliveRef.current) return;
    if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
    if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
    // Resizing the canvas clears it, which is exactly what a full frame wants.
    const context = canvas.getContext("2d", {
      alpha: false,
      willReadFrequently: true,
    });
    context?.drawImage(bitmap, 0, 0);
    if (!frameReadyRef.current) {
      frameReadyRef.current = true;
      setFrameReady(true);
    }
  }, []);

  /** Paint a dirty crop at the same scale as the persistent canvas. */
  const drawCrop = useCallback(
    (bitmap: ImageBitmap, x: number, y: number, screenWidth: number, screenHeight: number) => {
      const canvas = canvasRef.current;
      if (!canvas || !aliveRef.current) return;
      const context = canvas.getContext("2d", {
        alpha: false,
        willReadFrequently: true,
      });
      const scaleX = canvas.width / screenWidth;
      const scaleY = canvas.height / screenHeight;
      context?.drawImage(
        bitmap,
        Math.round(x * scaleX),
        Math.round(y * scaleY),
        bitmap.width,
        bitmap.height,
      );
    },
    [],
  );

  const decodeNext = useCallback(async () => {
    if (decodingRef.current) return;
    decodingRef.current = true;
    try {
      while (aliveRef.current) {
        const blob = pendingFramesRef.current.shift();
        if (!blob) break;
        const startedAt = performance.now();
        try {
          let header: DataView | null = null;
          if (blob.size >= FRAME_HEADER_LEN) {
            const view = new DataView(
              await blob.slice(0, FRAME_HEADER_LEN).arrayBuffer(),
            );
            if (view.getUint32(0, false) === FRAME_MAGIC) header = view;
          }

          if (!header) {
            // An older host, or a session that never negotiated partial frames.
            const bitmap = await createImageBitmap(blob);
            drawFullFrame(bitmap);
            bitmap.close();
          } else {
            const flags = header.getUint8(4);
            const partial = (flags & 1) !== 0;
            const multi = (flags & 2) !== 0;
            const screenWidth = header.getUint16(14, false);
            const screenHeight = header.getUint16(16, false);

            if (multi) {
              // Once a partial frame is seen, keep cumulative crops queued even
              // if the stream-mode message was lost.
              partialModeRef.current = true;
              if (frameReadyRef.current && screenWidth > 0 && screenHeight > 0) {
                const countView = new DataView(
                  await blob.slice(FRAME_HEADER_LEN, FRAME_HEADER_LEN + 2).arrayBuffer(),
                );
                const count = countView.getUint16(0, false);
                let offset = FRAME_HEADER_LEN + 2;
                for (let i = 0; i < count && offset + 12 <= blob.size; i += 1) {
                  const meta = new DataView(
                    await blob.slice(offset, offset + 12).arrayBuffer(),
                  );
                  const cropX = meta.getUint16(0, false);
                  const cropY = meta.getUint16(2, false);
                  const length = meta.getUint32(8, false);
                  offset += 12;
                  if (length === 0 || offset + length > blob.size) break;
                  const bitmap = await createImageBitmap(
                    blob.slice(offset, offset + length),
                  );
                  drawCrop(bitmap, cropX, cropY, screenWidth, screenHeight);
                  bitmap.close();
                  offset += length;
                }
              }
            } else {
              const bitmap = await createImageBitmap(blob.slice(FRAME_HEADER_LEN));
              if (partial) {
                partialModeRef.current = true;
                if (frameReadyRef.current && screenWidth > 0 && screenHeight > 0) {
                  drawCrop(
                    bitmap,
                    header.getUint16(6, false),
                    header.getUint16(8, false),
                    screenWidth,
                    screenHeight,
                  );
                }
              } else {
                drawFullFrame(bitmap);
              }
              bitmap.close();
            }
          }

          const elapsed = performance.now() - startedAt;
          const auto = autoStatsRef.current;
          auto.decodeMs = auto.decodeMs === 0 ? elapsed : auto.decodeMs * 0.8 + elapsed * 0.2;
        } catch {
          // A truncated frame can be skipped; the next one will replace it.
        }
      }
    } finally {
      decodingRef.current = false;
      fitCanvas();
      if (pendingFramesRef.current.length) void decodeNext();
    }
  }, [drawCrop, drawFullFrame, fitCanvas]);

  const enqueueFrame = useCallback(
    (blob: Blob) => {
      const auto = autoStatsRef.current;
      auto.received += 1;
      const queue = pendingFramesRef.current;
      if (partialModeRef.current) {
        // Crops are cumulative: never drop one unless the backlog is unsafe.
        if (queue.length >= MAX_PENDING_FRAMES) {
          queue.shift();
          auto.dropped += 1;
        }
        queue.push(blob);
      } else {
        // Full frames supersede each other.
        if (queue.length) {
          auto.dropped += queue.length;
          queue.length = 0;
        }
        queue.push(blob);
      }
      void decodeNext();
    },
    [decodeNext],
  );

  /** Decode one Annex B H.264 access unit. The caller serializes these. */
  const decodeVideoFrame = useCallback(
    async (blob: Blob) => {
      if (!aliveRef.current || !videoModeRef.current) return;
      const decoder = videoDecoderRef.current;
      if (
        !decoder ||
        decoder.state !== "configured" ||
        blob.size < VIDEO_HEADER_LEN ||
        typeof EncodedVideoChunk === "undefined"
      ) {
        return;
      }
      const header = new DataView(
        await blob.slice(0, VIDEO_HEADER_LEN).arrayBuffer(),
      );
      if (header.getUint32(0, false) !== VIDEO_MAGIC) {
        // A JPEG frame raced the mode switch; the JPEG queue handles it.
        enqueueFrame(blob);
        return;
      }
      if (header.getUint16(14, false) !== videoGenerationRef.current) {
        // Left over from the encoder that ran before the codec switch.
        return;
      }
      const keyframe = (header.getUint8(4) & 1) !== 0;
      const ptsMs = header.getUint32(6, false);
      if (ptsMs < lastRawPtsRef.current) {
        videoStatsRef.current.back += 1;
      }
      lastRawPtsRef.current = ptsMs;
      if (awaitingKeyframeRef.current && !keyframe) {
        videoStatsRef.current.skip += 1;
        reportVideoIssue(`H.264 delta arrived before the keyframe (pts ${ptsMs} ms)`);
        return;
      }
      if (keyframe) awaitingKeyframeRef.current = false;
      const data = await blob.slice(VIDEO_HEADER_LEN).arrayBuffer();
      const timestamp = Math.max(ptsMs * 1000, lastVideoPtsRef.current + 1);
      lastVideoPtsRef.current = timestamp;
      videoStatsRef.current.dec += 1;
      try {
        decoder.decode(
          new EncodedVideoChunk({
            type: keyframe ? "key" : "delta",
            timestamp,
            data,
          }),
        );
      } catch (error) {
        reportVideoIssue(
          `H.264 decode rejected at ${ptsMs} ms: ${
            error instanceof Error ? error.message : String(error)
          }`,
          true,
        );
      }
    },
    [enqueueFrame, reportVideoIssue],
  );

  /**
   * Feed H.264 access units to the decoder strictly in arrival order. Blob
   * reads are asynchronous and can resolve out of order; decoding a P-frame
   * before its keyframe produces exactly the short scrambled frames seen on
   * the canvas.
   */
  const handleVideoFrame = useCallback(
    (blob: Blob) => {
      videoChainRef.current = videoChainRef.current
        .then(() => decodeVideoFrame(blob))
        .catch(() => undefined);
    },
    [decodeVideoFrame],
  );

  useEffect(() => {
    aliveRef.current = true;
    displayRestoredRef.current = false;
    const ws = new WebSocket(session.wsUrl);
    ws.binaryType = "blob";
    wsRef.current = ws;

    ws.onopen = () => {
      if (!aliveRef.current) return;
      setPhase("live");
    };

    ws.onmessage = (event) => {
      if (!aliveRef.current) return;
      if (event.data instanceof Blob) {
        // Background tabs stay connected and only skip JPEG decoding.
        if (!activeRef.current) {
          // Skipped H.264 frames break the decoder's reference chain, so hold
          // the picture until a keyframe when this pane becomes active again.
          if (videoModeRef.current) awaitingKeyframeRef.current = true;
          return;
        }
        if (videoModeRef.current) {
          videoStatsRef.current.rx += 1;
          void handleVideoFrame(event.data);
        } else {
          enqueueFrame(event.data);
        }
        return;
      }
      if (typeof event.data !== "string") return;
      try {
        const message = JSON.parse(event.data) as {
          type: string;
          hostname?: string;
          width?: number;
          height?: number;
          inputEnabled?: boolean;
          enabled?: boolean;
          partial?: boolean;
          codec?: string;
          generation?: number;
          secureLogin?: boolean;
          sas?: boolean;
          secure?: boolean;
          clipboard?: boolean;
          text?: string;
          fps?: number;
          kbps?: number;
          captureMs?: number;
          encodeMs?: number;
          shape?: string;
          ms?: number;
          message?: string;
          reason?: string;
          error?: string;
          entries?: RemoteFileEntry[];
          home?: string;
          drives?: string[];
          path?: string;
          transferId?: number;
          name?: string;
          size?: number;
          data?: string;
          displays?: RemoteDisplay[];
          selected?: number;
        };
        switch (message.type) {
          case "hello":
            if (message.hostname) setHostname(message.hostname);
            setSecureLogin(!!message.secureLogin);
            setSasSupported(!!message.sas);
            clipboardEnabledRef.current = !!message.clipboard;
            if (message.clipboard) {
              void api
                .readClipboard()
                .then((text) => {
                  lastLocalClipboardRef.current = text;
                })
                .catch(() => undefined);
            }
            setStats((current) => ({
              ...current,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
            }));
            break;
          case "clipboard":
            if (typeof message.text === "string") {
              lastLocalClipboardRef.current = message.text;
              void api.writeClipboard(message.text).catch(() => undefined);
            }
            break;
          case "file_list":
            setFilesPath(message.path ?? filesPathRef.current);
            setFilesHome(message.home ?? "");
            setFilesDrives(message.drives ?? []);
            setFilesEntries(message.entries ?? []);
            setFilesError(message.error || null);
            break;
          case "file_start":
            if (typeof message.transferId === "number") {
              const transfer = fileTransfersRef.current.find(
                (item) => item.id === message.transferId,
              );
              updateFileTransfer(message.transferId, {
                name: message.name ?? "download",
                total: message.size ?? 0,
              });
              if (transfer?.savePath) {
                const savePath = transfer.savePath;
                fileWriteChainRef.current = fileWriteChainRef.current
                  .then(() => api.writeFileChunk(savePath, "", false))
                  .catch(() => undefined);
              }
            }
            break;
          case "file_chunk": {
            const id = message.transferId ?? 0;
            const data = message.data ?? "";
            const transfer = fileTransfersRef.current.find((item) => item.id === id);
            if (!transfer || !transfer.savePath) break;
            const append = fileStartedRef.current.has(id);
            fileStartedRef.current.add(id);
            const bytes = Math.floor((data.length * 3) / 4);
            fileWriteChainRef.current = fileWriteChainRef.current
              .then(() => api.writeFileChunk(transfer.savePath!, data, append))
              .then(() => {
                const current = fileTransfersRef.current.find((item) => item.id === id);
                if (!current) return;
                updateFileTransfer(id, {
                  done: Math.min(current.total, current.done + bytes),
                });
              })
              .catch(() => {
                updateFileTransfer(id, {
                  state: "error",
                  error: "Could not write the local file",
                });
              });
            break;
          }
          case "file_done": {
            const id = message.transferId ?? 0;
            const transfer = fileTransfersRef.current.find((item) => item.id === id);
            fileStartedRef.current.delete(id);
            updateFileTransfer(id, {
              state: message.error ? "error" : "done",
              error: message.error || undefined,
            });
            if (transfer?.direction === "up" && !message.error) {
              requestFileList(filesPathRef.current);
            }
            break;
          }
          case "file_op_done":
            if (message.error) {
              setFilesError(message.error);
            } else {
              requestFileList(filesPathRef.current);
            }
            break;
          case "stats":
            if (typeof message.fps === "number") hostFpsRef.current = message.fps;
            setStats((current) => ({
              ...current,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
              secure: message.secure ?? current.secure,
              fps: message.fps ?? current.fps,
              kbps: message.kbps ?? current.kbps,
              captureMs: message.captureMs ?? current.captureMs,
              encodeMs: message.encodeMs ?? current.encodeMs,
            }));
            break;
          case "latency":
            setLatency(typeof message.ms === "number" ? message.ms : null);
            break;
          case "cursor_mode":
            setCursorOverlay(!!message.enabled);
            break;
          case "stream_mode":
            partialModeRef.current = !!message.partial;
            break;
          case "video_mode":
            if (message.enabled) {
              videoRequestedRef.current = true;
              videoGenerationRef.current = message.generation ?? 0;
              pendingFramesRef.current = [];
              startVideoDecoder(message.codec || "avc1.42E028");
            } else {
              videoRequestedRef.current = false;
              stopVideoDecoder();
              setVideoCodec("");
            }
            break;
          case "displays": {
            const offered = Array.isArray(message.displays)
              ? message.displays
              : null;
            if (offered) {
              setDisplays(offered);
            }
            if (typeof message.selected === "number") {
              setSelectedDisplay(message.selected);
            }
            // On the first display list of a session, restore the display
            // this viewer last picked for this host (for example "All
            // displays") instead of staying on the host default. Only once:
            // the host confirms with another list, and a failed switch that
            // reverts must not be retried in a loop.
            if (!displayRestoredRef.current) {
              displayRestoredRef.current = true;
              const remembered = readRememberedDisplay(session.hostId);
              if (
                remembered !== null &&
                offered?.some((display) => display.index === remembered) &&
                remembered !== message.selected
              ) {
                setSelectedDisplay(remembered);
                if (ws.readyState === WebSocket.OPEN) {
                  ws.send(JSON.stringify({ t: "select_display", index: remembered }));
                }
              }
            }
            break;
          }
          case "video_gap":
            // The local bridge refused an encoded frame. Every following delta
            // refers to it, so hold the last good picture until the host sends
            // a keyframe.
            if (videoModeRef.current) {
              awaitingKeyframeRef.current = true;
              reportVideoIssue("the local bridge dropped an H.264 frame");
            }
            break;
          case "cursor":
            setCursorShape(message.shape || "default");
            break;
          case "input_state":
            setStats((current) => ({
              ...current,
              inputEnabled: !!message.enabled,
            }));
            break;
          case "info":
            if (message.message) setLoginStatus(message.message);
            break;
          case "error":
            endedRef.current = true;
            setEnded(message.message || "The remote session failed.");
            break;
          case "closed":
            endedRef.current = true;
            setEnded(message.reason || "The remote session ended.");
            break;
          default:
            break;
        }
      } catch {
        // Ignore malformed control messages from the local bridge.
      }
    };

    ws.onerror = () => {
      if (!aliveRef.current) return;
      endedRef.current = true;
      setEnded("Could not open the local viewer stream.");
    };

    ws.onclose = () => {
      if (!aliveRef.current || endedRef.current) return;
      endedRef.current = true;
      setEnded("The remote connection closed.");
    };

    return () => {
      aliveRef.current = false;
      releaseRemoteInput();
      if (pointerRafRef.current !== null) {
        cancelAnimationFrame(pointerRafRef.current);
      }
      ws.close();
      wsRef.current = null;
    };
  }, [enqueueFrame, handleVideoFrame, releaseRemoteInput, reportVideoIssue, requestFileList, session.wsUrl, startVideoDecoder, stopVideoDecoder, updateFileTransfer]);

  // The sidebar's File Transfer shortcut asks the active viewer pane to open
  // its file browser.
  useEffect(() => {
    const open = (event: Event) => {
      const detail = (event as CustomEvent<{ viewerId?: number }>).detail;
      if (detail?.viewerId !== undefined && detail.viewerId !== session.viewerId) return;
      openFiles();
    };
    window.addEventListener("rdesk-open-files", open);
    return () => window.removeEventListener("rdesk-open-files", open);
  }, [openFiles, session.viewerId]);

  // Keep the remote clipboard current with the local one. Reading on window
  // focus removes the delay when switching back to rDesk to paste.
  useEffect(() => {
    const timer = window.setInterval(() => {
      void syncLocalClipboard();
    }, 400);
    const focus = () => {
      void syncLocalClipboard();
    };
    window.addEventListener("focus", focus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", focus);
    };
  }, [syncLocalClipboard]);

  // Coming back to this pane after another session may have skipped H.264
  // frames, so wait for a fresh keyframe instead of decoding orphaned deltas.
  useEffect(() => {
    if (!active || !videoModeRef.current) return;
    awaitingKeyframeRef.current = true;
    sendJson({ t: "request_keyframe" });
  }, [active, sendJson]);

  // Periodic H.264 pipeline counters: received chunks at the webview, chunks
  // actually fed to the decoder, decoded output frames, held deltas, and
  // backward presentation timestamps. A gap between rx/dec/out means frames
  // are being lost somewhere in transit.
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (!videoModeRef.current) return;
      const stats = videoStatsRef.current;
      reportVideoIssue(
        `h264 rx ${stats.rx}, dec ${stats.dec}, out ${stats.out}, held ${stats.skip}, ` +
          `pts back ${stats.back}, last pts ${lastRawPtsRef.current} ms`,
        true,
      );
    }, 10000);
    return () => window.clearInterval(timer);
  }, [reportVideoIssue]);

  useEffect(() => {
    if (!ended) return;
    stopVideoDecoder();
    releaseRemoteInput();
    wsRef.current?.close();
  }, [ended, releaseRemoteInput, stopVideoDecoder]);

  useEffect(() => {
    secureRef.current = stats.secure;
    if (!stats.secure) autoSignInPendingRef.current = false;
    if (wasSecureRef.current && !stats.secure && signInOpen) {
      setSignInOpen(false);
      setLoginPassword("");
      setShowLoginPassword(false);
      setLoginStatus(null);
    }
    wasSecureRef.current = stats.secure;
  }, [signInOpen, stats.secure]);

  useEffect(() => () => stopVideoDecoder(), [stopVideoDecoder]);

  // Load the saved Windows credentials for this host once, so the toolbar can
  // sign in without opening the panel. The fields stay available for editing
  // if the saved password is wrong.
  useEffect(() => {
    if (!session.hostId) return;
    let cancelled = false;
    api
      .getDeviceLogin(session.hostId)
      .then((saved) => {
        if (cancelled || !saved) {
          if (!cancelled) setHasSavedCredentials(false);
          return;
        }
        setLoginUser(saved.username);
        setLoginPassword(saved.password);
        setRememberLogin(true);
        savedLoginRef.current = true;
        setHasSavedCredentials(!!saved.password);
      })
      .catch(() => {
        if (!cancelled) setHasSavedCredentials(false);
      });
    return () => {
      cancelled = true;
    };
  }, [session.hostId]);

  useEffect(() => {
    if (!inputAllowed) {
      setSignInOpen(false);
      setLoginPassword("");
    }
  }, [inputAllowed]);

  // Scale the remote canvas to fit when the window, tab strip or fullscreen
  // state changes the space available. The host display is never resized (no
  // mode-switch blanking); the viewer letterboxes/scales the stream instead.
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const observer = new ResizeObserver(() => fitCanvas());
    observer.observe(stage);
    return () => {
      observer.disconnect();
    };
  }, [fitCanvas]);

  useEffect(() => {
    if (!stats.inputEnabled) releaseRemoteInput();
  }, [stats.inputEnabled, releaseRemoteInput]);

  // Entering view-only mode must not leave a remote key or button held down,
  // and a pointer message queued for the next animation frame must not slip
  // through after the switch.
  useEffect(() => {
    if (!viewOnly) return;
    releaseRemoteInput();
    setFocused(false);
    if (pointerRafRef.current !== null) {
      cancelAnimationFrame(pointerRafRef.current);
      pointerRafRef.current = null;
    }
  }, [releaseRemoteInput, viewOnly]);

  // "Adaptive" nurses the stream between the fixed presets. It steps down when
  // frames are dropped, decode is slow, or the host cannot sustain the frame
  // rate it was asked for; it steps back up only after a quiet stretch and
  // never past a rung that already failed to keep up. Idle screens send too
  // few frames to judge, so those intervals are skipped.
  useEffect(() => {
    if (phase !== "live" || quality !== "auto" || videoCodec) return;
    const auto = autoStatsRef.current;
    if (!auto.lastChange) auto.lastChange = performance.now();

    const timer = window.setInterval(() => {
      const received = auto.received;
      const dropped = auto.dropped;
      const decodeMs = auto.decodeMs;
      auto.received = 0;
      auto.dropped = 0;
      if (received < 4) return;

      const now = performance.now();
      const index = PRESET_ORDER.indexOf(autoPresetRef.current);
      const hostFps = hostFpsRef.current;
      const hostSlow =
        hostFps > 0 && hostFps < PRESETS[autoPresetRef.current].fps * 0.9;
      const change = (next: PresetId) => {
        autoPresetRef.current = next;
        setAutoPreset(next);
        auto.lastChange = now;
        applyPreset(next);
      };

      if (dropped / received > 0.15 || decodeMs > 26 || hostSlow) {
        if (index > 0 && now - auto.lastChange > 3000) {
          if (hostSlow) autoCeilingRef.current = index - 1;
          change(PRESET_ORDER[index - 1]);
        }
        return;
      }

      if (
        dropped / received < 0.04 &&
        decodeMs < 14 &&
        index < PRESET_ORDER.length - 1 &&
        index < autoCeilingRef.current &&
        now - auto.lastChange > 15000
      ) {
        change(PRESET_ORDER[index + 1]);
      }
    }, 2000);

    return () => window.clearInterval(timer);
  }, [applyPreset, phase, quality, videoCodec]);

  useEffect(() => {
    if (active) return;
    releaseRemoteInput();
    setFocused(false);
    if (
      document.fullscreenElement &&
      rootRef.current?.contains(document.fullscreenElement)
    ) {
      void document.exitFullscreen().catch(() => undefined);
    }
  }, [active, releaseRemoteInput]);

  useEffect(() => {
    const onFullscreen = () => setFullscreen(!!document.fullscreenElement);
    document.addEventListener("fullscreenchange", onFullscreen);
    return () => document.removeEventListener("fullscreenchange", onFullscreen);
  }, []);

  useEffect(() => {
    if (!active) return;
    document.body.classList.toggle("viewer-maximized", maximized);
    return () => document.body.classList.remove("viewer-maximized");
  }, [active, maximized]);

  useEffect(() => {
    if (!active) setMenuOpen(false);
  }, [active]);

  useEffect(() => {
    if (!menuOpen) return;
    const close = (event: PointerEvent) => {
      if (!menuRef.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setMenuOpen(false);
      }
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  useEffect(() => {
    const onUp = (event: MouseEvent) => {
      const button = MOUSE_BUTTONS[event.button];
      if (!button || !pressedButtonsRef.current.has(button)) return;
      const pointer = lastPointerRef.current ?? { x: 0.5, y: 0.5 };
      sendJson({ t: "button", button, down: false, ...pointer });
      pressedButtonsRef.current.delete(button);
    };
    window.addEventListener("mouseup", onUp);
    return () => window.removeEventListener("mouseup", onUp);
  }, [sendJson]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (event: WheelEvent) => {
      if (!inputAllowedRef.current) return;
      event.preventDefault();
      sendJson({ t: "wheel", dx: event.deltaX, dy: event.deltaY });
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [sendJson]);

  useEffect(() => {
    return () => {
      releaseRemoteInput();
      if (touchRef.current?.timer != null) window.clearTimeout(touchRef.current.timer);
      touchRef.current = null;
      twoTouchRef.current = null;
      if (pointerRafRef.current !== null) cancelAnimationFrame(pointerRafRef.current);
    };
  }, [releaseRemoteInput]);

  function mapPoint(clientX: number, clientY: number) {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    if (
      clientX < rect.left ||
      clientY < rect.top ||
      clientX > rect.right ||
      clientY > rect.bottom
    ) {
      return null;
    }
    return {
      x: Math.min(1, Math.max(0, (clientX - rect.left) / rect.width)),
      y: Math.min(1, Math.max(0, (clientY - rect.top) / rect.height)),
    };
  }

  /** Move the remote cursor, coalesced to one message per frame. */
  function movePointer(point: { x: number; y: number }) {
    lastPointerRef.current = point;
    if (pointerRafRef.current === null) {
      pointerRafRef.current = requestAnimationFrame(() => {
        pointerRafRef.current = null;
        if (!inputAllowedRef.current) return;
        const latest = lastPointerRef.current;
        if (latest) sendJson({ t: "pointer", ...latest });
      });
    }
  }

  function pressButton(button: string, point: { x: number; y: number }) {
    lastPointerRef.current = point;
    pressedButtonsRef.current.add(button);
    sendJson({ t: "button", button, down: true, ...point });
  }

  function releaseButton(button: string, point: { x: number; y: number }) {
    pressedButtonsRef.current.delete(button);
    sendJson({ t: "button", button, down: false, ...point });
  }

  function onMouseMove(event: React.MouseEvent<HTMLCanvasElement>) {
    if (!inputAllowed) return;
    const point = mapPoint(event.clientX, event.clientY);
    if (!point) return;
    movePointer(point);
  }

  function onMouseDown(event: React.MouseEvent<HTMLCanvasElement>) {
    stageRef.current?.focus();
    if (!inputAllowed) return;
    const button = MOUSE_BUTTONS[event.button];
    const point = mapPoint(event.clientX, event.clientY);
    if (!button || !point) return;
    event.preventDefault();
    pressButton(button, point);
  }

  function onMouseUp(event: React.MouseEvent<HTMLCanvasElement>) {
    if (!inputAllowed) return;
    const button = MOUSE_BUTTONS[event.button];
    if (!button) return;
    const point =
      mapPoint(event.clientX, event.clientY) ??
      lastPointerRef.current ?? { x: 0.5, y: 0.5 };
    event.preventDefault();
    releaseButton(button, point);
  }

  function cancelSingleTouch() {
    const held = touchRef.current;
    if (!held) return;
    if (held.timer !== null) window.clearTimeout(held.timer);
    touchRef.current = null;
    if (held.pressed) releaseButton(held.button, held.point);
  }

  function beginTwoTouch(touches: React.TouchList) {
    const pair = Array.from(touches).slice(0, 2);
    if (pair.length < 2) return;
    const mid = {
      x: (pair[0].clientX + pair[1].clientX) / 2,
      y: (pair[0].clientY + pair[1].clientY) / 2,
    };
    const distance = Math.max(
      1,
      Math.hypot(
        pair[0].clientX - pair[1].clientX,
        pair[0].clientY - pair[1].clientY,
      ),
    );
    twoTouchRef.current = {
      startDistance: distance,
      startMid: mid,
      lastMid: mid,
      startZoom: viewportRef.current.zoom,
      mode: "undecided",
    };
  }

  /**
   * Touch maps onto the left mouse button: a tap clicks, a drag moves the remote
   * cursor, and holding still turns the press into a right click (the usual
   * remote-desktop gesture for a phone). Two fingers pinch to zoom the local
   * view, pan while zoomed, or scroll the remote desktop when at fit size.
   */
  function onTouchStart(event: React.TouchEvent<HTMLCanvasElement>) {
    stageRef.current?.focus();
    if (!inputAllowed) return;
    if (event.touches.length >= 2) {
      event.preventDefault();
      cancelSingleTouch();
      if (!twoTouchRef.current) beginTwoTouch(event.touches);
      return;
    }
    if (touchRef.current || twoTouchRef.current) return;
    const touch = event.changedTouches[0];
    if (!touch) return;
    const point = mapPoint(touch.clientX, touch.clientY);
    if (!point) return;
    event.preventDefault();
    movePointer(point);
    const timer = window.setTimeout(() => {
      const held = touchRef.current;
      if (!held || held.moved || held.pressed) return;
      // Long press with no movement: send a right click at the same spot.
      held.button = "right";
      held.pressed = true;
      pressButton("right", held.point);
    }, LONG_PRESS_MS);
    touchRef.current = {
      id: touch.identifier,
      start: point,
      point,
      moved: false,
      pressed: false,
      timer,
      button: "left",
    };
  }

  function onTouchMove(event: React.TouchEvent<HTMLCanvasElement>) {
    if (!inputAllowedRef.current) return;
    const two = twoTouchRef.current;
    if (two) {
      if (event.touches.length < 2) return;
      event.preventDefault();
      const pair = Array.from(event.touches).slice(0, 2);
      const mid = {
        x: (pair[0].clientX + pair[1].clientX) / 2,
        y: (pair[0].clientY + pair[1].clientY) / 2,
      };
      const distance = Math.max(
        1,
        Math.hypot(
          pair[0].clientX - pair[1].clientX,
          pair[0].clientY - pair[1].clientY,
        ),
      );
      const viewport = viewportRef.current;
      if (two.mode === "undecided") {
        const ratio = distance / two.startDistance;
        const moved = Math.hypot(
          mid.x - two.startMid.x,
          mid.y - two.startMid.y,
        );
        if (moved < 6 && Math.abs(ratio - 1) < 0.05) return;
        if (Math.abs(ratio - 1) >= 0.07) {
          two.mode = "zoom";
        } else {
          two.mode = two.startZoom > 1.01 ? "pan" : "scroll";
          two.lastMid = mid;
          return;
        }
      }
      if (two.mode === "zoom") {
        viewport.zoom = Math.min(
          5,
          Math.max(1, two.startZoom * (distance / two.startDistance)),
        );
        if (viewport.zoom <= 1.001) {
          viewport.zoom = 1;
          viewport.panX = 0;
          viewport.panY = 0;
        }
        applyViewportTransform();
        return;
      }
      const dx = mid.x - two.lastMid.x;
      const dy = mid.y - two.lastMid.y;
      two.lastMid = mid;
      if (two.mode === "pan") {
        viewport.panX += dx;
        viewport.panY += dy;
        applyViewportTransform();
      } else if (Math.abs(dx) > 0.2 || Math.abs(dy) > 0.2) {
        sendJson({ t: "wheel", dx: -dx, dy: -dy });
      }
      return;
    }

    const held = touchRef.current;
    if (!held) return;
    const touch = Array.from(event.changedTouches).find(
      (candidate) => candidate.identifier === held.id,
    );
    if (!touch) return;
    const point = mapPoint(touch.clientX, touch.clientY);
    if (!point) return;
    event.preventDefault();
    if (!held.moved) {
      // A little slack so a shaky tap is not read as a drag. Measured in canvas
      // pixels, because the normalized coordinates have no scale of their own.
      const rect = canvasRef.current?.getBoundingClientRect();
      const dx = (point.x - held.start.x) * (rect?.width ?? 0);
      const dy = (point.y - held.start.y) * (rect?.height ?? 0);
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
      held.moved = true;
      if (held.timer !== null) window.clearTimeout(held.timer);
      held.timer = null;
      if (!held.pressed) {
        held.pressed = true;
        held.button = "left";
        pressButton("left", held.point);
      }
    }
    held.point = point;
    movePointer(point);
  }

  function onTouchEnd(event: React.TouchEvent<HTMLCanvasElement>) {
    if (twoTouchRef.current) {
      event.preventDefault();
      if (event.touches.length >= 2) {
        beginTwoTouch(event.touches);
      } else {
        twoTouchRef.current = null;
        setZoomPercent(Math.round(viewportRef.current.zoom * 100));
      }
      return;
    }
    const held = touchRef.current;
    if (!held) return;
    // Release when this contact is the one that ended. A cancel can be delivered
    // without the identifier, so anything still down also ends the press.
    const ended = Array.from(event.changedTouches).some(
      (candidate) => candidate.identifier === held.id,
    );
    const stillDown = Array.from(event.touches).some(
      (candidate) => candidate.identifier === held.id,
    );
    if (!ended && (stillDown || event.type !== "touchcancel")) return;
    event.preventDefault();
    if (held.timer !== null) window.clearTimeout(held.timer);
    touchRef.current = null;
    const point = held.point ?? lastPointerRef.current ?? { x: 0.5, y: 0.5 };
    if (held.pressed) {
      releaseButton(held.button, point);
    } else if (!held.moved && event.type !== "touchcancel") {
      pressButton("left", point);
      releaseButton("left", point);
    }
  }

  function tapRemoteKey(code: string, key: string) {
    if (!inputAllowedRef.current) return;
    const mods = { ...stickyModifiersRef.current };
    sendJson({ t: "key", code, key, down: true, mods, repeat: false });
    sendJson({ t: "key", code, key, down: false, mods, repeat: false });
    if (mods.ctrl || mods.shift || mods.alt || mods.meta) {
      releaseStickyModifiers();
    }
  }

  function typeRemoteChar(ch: string) {
    if (!inputAllowedRef.current) return;
    const mods = { ...stickyModifiersRef.current };
    const key = mods.shift ? SHIFTED_CHARS[ch] ?? ch.toUpperCase() : ch;
    const info = keyInfoForChar(key);
    sendJson({
      t: "key",
      code: info.code,
      key: info.key,
      down: true,
      mods,
      repeat: false,
    });
    sendJson({
      t: "key",
      code: info.code,
      key: info.key,
      down: false,
      mods,
      repeat: false,
    });
    if (mods.ctrl || mods.shift || mods.alt || mods.meta) {
      releaseStickyModifiers();
    }
  }

  function fromViewerControls(target: EventTarget) {
    return (
      target instanceof HTMLElement &&
      !!target.closest(".signin-panel")
    );
  }

  function combinedMods(event: React.KeyboardEvent<HTMLDivElement>) {
    const sticky = stickyModifiersRef.current;
    return {
      ctrl: event.ctrlKey || sticky.ctrl,
      alt: event.altKey || sticky.alt,
      shift: event.shiftKey || sticky.shift,
      meta: event.metaKey || sticky.meta,
    };
  }

  function onKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (fromViewerControls(event.target)) return;
    if (!inputAllowed) return;
    if (event.code === "F11") return;
    if (event.code === "F12") return;
    if (event.code === "Escape" && fullscreen) return;
    const mods = combinedMods(event);
    // Push the local clipboard before the remote sees Ctrl+V, so a paste right
    // after switching to rDesk can never use the previous clipboard.
    if (
      clipboardEnabledRef.current &&
      (mods.ctrl || mods.meta) &&
      event.code === "KeyV"
    ) {
      event.preventDefault();
      event.stopPropagation();
      const key = event.key;
      void syncLocalClipboardNow().finally(() => {
        sendJson({ t: "key", code: "KeyV", key, down: true, mods });
        sendJson({ t: "key", code: "KeyV", key, down: false, mods });
      });
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    pressedKeysRef.current.set(event.code, { key: event.key });
    sendJson({
      t: "key",
      code: event.code,
      key: event.key,
      down: true,
      mods,
      repeat: event.repeat,
    });
  }

  function onKeyUp(event: React.KeyboardEvent<HTMLDivElement>) {
    if (fromViewerControls(event.target)) return;
    if (event.code === "Escape" && fullscreen) return;
    const pressed = pressedKeysRef.current.get(event.code);
    if (!pressed) return;
    event.preventDefault();
    event.stopPropagation();
    pressedKeysRef.current.delete(event.code);
    const mods = combinedMods(event);
    sendJson({
      t: "key",
      code: event.code,
      key: pressed.key,
      down: false,
      mods,
      repeat: false,
    });
    if (mods.ctrl || mods.alt || mods.shift || mods.meta) {
      const sticky = stickyModifiersRef.current;
      if (sticky.ctrl || sticky.alt || sticky.shift || sticky.meta) {
        releaseStickyModifiers();
      }
    }
  }

  function chooseQuality(next: QualityChoice) {
    const auto = autoStatsRef.current;
    auto.received = 0;
    auto.dropped = 0;
    auto.decodeMs = 0;
    auto.lastChange = performance.now();
    // An explicit choice resets the adaptive ceiling so the next Adaptive run
    // can probe the ladder again.
    autoCeilingRef.current = PRESET_ORDER.length - 1;
    setQuality(next);
    if (next === "auto") return;
    autoPresetRef.current = next;
    setAutoPreset(next);
    applyPreset(next);
  }

  const sendSas = useCallback(() => {
    if (!inputAllowedRef.current) return;
    setLoginStatus("Sending Ctrl+Alt+Del…");
    sendJson({ t: "send_sas" });
  }, [sendJson]);

  /**
   * Types the Windows sign-in into the remote desktop. The password is only
   * sent on this explicit action, and is written to the DPAPI store only when
   * "Remember on this PC" is checked.
   */
  const sendLogin = useCallback(() => {
    if (!inputAllowedRef.current) return;
    const username = loginUser.trim();
    const password = loginPassword;
    if (!password) {
      setSignInOpen(true);
      setLoginStatus("Enter the Windows password first.");
      return;
    }

    if (session.hostId) {
      if (rememberLogin) {
        api
          .saveDeviceLogin(session.hostId, username, password)
          .then(() => {
            savedLoginRef.current = true;
            setHasSavedCredentials(true);
          })
          .catch((error) => setLoginStatus(errorText(error)));
      } else if (savedLoginRef.current) {
        savedLoginRef.current = false;
        setHasSavedCredentials(false);
        api.forgetDeviceLogin(session.hostId).catch(() => undefined);
      }
    }

    sendJson({
      t: "login",
      username,
      password,
      submit: true,
      sas: false,
      dismissLock: secureLogin,
    });
    sendJson({
      t: "viewer_log",
      message: `sign-in: sent login (account ${username.length} chars, password ${password.length} chars, dismiss ${secureLogin})`,
    });
    setLoginStatus(
      secureLogin
        ? "Swiping up the lock screen, then signing in…"
        : "Signing in on the remote desktop…",
    );
  }, [
    loginPassword,
    loginUser,
    rememberLogin,
    secureLogin,
    sendJson,
    session.hostId,
  ]);

  function closeSignIn() {
    setSignInOpen(false);
    setLoginPassword("");
    setShowLoginPassword(false);
    setLoginStatus(null);
  }

  function handleSignInAction() {
    if (signInOpen) {
      closeSignIn();
      return;
    }
    if (hasSavedCredentials && loginPassword) {
      sendJson({
        t: "viewer_log",
        message: `sign-in: one-click attempt (secure ${secureRef.current})`,
      });
      autoSignInPendingRef.current = true;
      sendLogin();
      window.setTimeout(() => {
        if (!autoSignInPendingRef.current) return;
        autoSignInPendingRef.current = false;
        if (secureRef.current) {
          setSignInOpen(true);
          setLoginStatus("Sign-in did not complete. Check the account and password.");
        }
      }, 5000);
      return;
    }
    sendJson({
      t: "viewer_log",
      message: `sign-in: opening panel (saved ${hasSavedCredentials}, password ${!!loginPassword}, secure ${secureRef.current})`,
    });
    setSignInOpen(true);
    setLoginStatus(null);
  }

  function closeViewer() {
    releaseRemoteInput();
    wsRef.current?.close();
    onClose();
  }

  const toggleFullscreen = useCallback(() => {
    const root = rootRef.current;
    if (!root) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen().catch(() => undefined);
    } else {
      void root.requestFullscreen().catch(() => undefined);
    }
  }, []);

  useEffect(() => {
    // F11 works wherever focus is, including before the stage has been clicked.
    // Capture phase: the stage forwards keys to the host, so this must run first.
    const onKey = (event: KeyboardEvent) => {
      if (!active || event.code !== "F11") return;
      event.preventDefault();
      event.stopPropagation();
      toggleFullscreen();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active, toggleFullscreen]);

  const activePreset: PresetId = quality === "auto" ? autoPreset : quality;
  const qualityMeta = PRESETS[activePreset];

  return (
    <div className={`viewer ${fullscreen ? "is-fullscreen" : ""}`} ref={rootRef}>
      <div
        className="viewer-stage"
        ref={stageRef}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onKeyUp={onKeyUp}
        onFocus={() => setFocused(true)}
        onBlur={() => {
          setFocused(false);
          releaseRemoteInput();
        }}
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) stageRef.current?.focus();
        }}
      >
        <canvas
          ref={canvasRef}
          className={`remote-canvas ${inputAllowed && focused ? "controlling" : ""}`}
          style={{
            visibility: frameReady ? "visible" : "hidden",
            // Local cursor with the remote shape: it tracks the mouse at the
            // display's refresh rate instead of the JPEG frame rate. When the
            // host embeds the pointer (view-only or older/WGC sessions), hide
            // the local one so there is only one cursor.
            cursor: cursorOverlay && stats.inputEnabled ? cursorShape : "none",
          }}
          onMouseMove={onMouseMove}
          onMouseDown={onMouseDown}
          onMouseUp={onMouseUp}
          onTouchStart={onTouchStart}
          onTouchMove={onTouchMove}
          onTouchEnd={onTouchEnd}
          onTouchCancel={onTouchEnd}
          onContextMenu={(event) => event.preventDefault()}
        />


        {filesOpen && !ended && (
          <div
            className="file-panel"
            role="dialog"
            aria-label="Remote files"
            onMouseDown={(event) => event.stopPropagation()}
            onKeyDown={(event) => {
              event.stopPropagation();
              if (event.key === "Escape") setFilesOpen(false);
            }}
          >
            <div className="file-head">
              <Folder size={15} />
              <strong>Remote files</strong>
              <button
                type="button"
                className="icon-button file-close"
                onClick={() => setFilesOpen(false)}
                aria-label="Close file transfer"
              >
                <X size={14} />
              </button>
            </div>

            <div className="file-pathbar">
              <button
                type="button"
                onClick={() => requestFileList(parentPath(filesPath))}
                title="Parent folder"
              >
                <ArrowUp size={14} />
              </button>
              <button
                type="button"
                onClick={() => requestFileList(filesHome || "C:\\Users")}
                title="Home folder"
              >
                Home
              </button>
              <input
                value={filesPath}
                onChange={(event) => setFilesPath(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    requestFileList(filesPath);
                  }
                }}
                placeholder="C:\Users"
                spellCheck={false}
              />
              <button
                type="button"
                className={currentPlaceSaved ? "active" : ""}
                onClick={toggleSavedPlace}
                title={
                  currentPlaceSaved
                    ? "Remove this saved location"
                    : "Save this location"
                }
              >
                <Star
                  size={14}
                  fill={currentPlaceSaved ? "currentColor" : "none"}
                />
              </button>
              <button
                type="button"
                onClick={() => requestFileList(filesPath)}
                title="Refresh"
              >
                <RefreshCw size={14} />
              </button>
            </div>

            {(filesDrives.length > 0 || savedPlaces.length > 0) && (
              <div className="file-places">
                {filesDrives.map((drive) => (
                  <button
                    key={drive}
                    type="button"
                    className={`file-place ${
                      samePath(drive, filesPath) ? "active" : ""
                    }`}
                    onClick={() => requestFileList(drive)}
                    title={drive}
                  >
                    <HardDrive size={12} />
                    {drive.replace(/[\\/]+$/, "")}
                  </button>
                ))}
                {savedPlaces.map((place) => (
                  <span
                    key={place.path}
                    className={`file-place saved ${
                      samePath(place.path, filesPath) ? "active" : ""
                    }`}
                  >
                    <button
                      type="button"
                      className="file-place-main"
                      onClick={() => requestFileList(place.path)}
                      title={place.path}
                    >
                      <Star size={11} />
                      {place.label || placeLabel(place.path)}
                    </button>
                    <button
                      type="button"
                      className="file-place-remove"
                      onClick={() => forgetPlace(place.path)}
                      title="Remove saved location"
                      aria-label={`Remove ${place.path}`}
                    >
                      <X size={10} />
                    </button>
                  </span>
                ))}
              </div>
            )}

            {filesError && <div className="file-error">{filesError}</div>}

            <div className="file-list">
              {filesEntries.map((entry) => (
                <div
                  className={`file-row ${entry.isDir ? "is-dir" : ""}`}
                  key={entry.path}
                  onClick={() => {
                    if (entry.isDir) requestFileList(entry.path);
                  }}
                >
                  {entry.isDir ? <Folder size={15} /> : <FileText size={15} />}
                  <button
                    type="button"
                    className="file-name"
                    onClick={(event) => {
                      if (entry.isDir) {
                        event.stopPropagation();
                        requestFileList(entry.path);
                      }
                    }}
                    title={entry.path}
                  >
                    {entry.name}
                  </button>
                  <span className="file-size">
                    {entry.isDir ? "" : formatFileSize(entry.size)}
                  </span>
                  <span className="file-date">{formatFileDate(entry.modifiedMs)}</span>
                  {!entry.isDir && (
                    <button
                      type="button"
                      className="file-action"
                      onClick={(event) => {
                        event.stopPropagation();
                        void downloadFile(entry);
                      }}
                      title="Download"
                    >
                      <Download size={14} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="file-action"
                    onClick={(event) => {
                      event.stopPropagation();
                      deleteFile(entry);
                    }}
                    title="Delete"
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              ))}
              {!filesEntries.length && !filesError && (
                <p className="file-empty">This folder is empty.</p>
              )}
            </div>

            <div className="file-actions">
              <button
                type="button"
                className="button secondary small"
                onClick={() => fileInputRef.current?.click()}
              >
                <Upload size={14} /> Upload
              </button>
              <button
                type="button"
                className="button secondary small"
                onClick={makeFolder}
              >
                <FolderPlus size={14} /> New folder
              </button>
              <input
                ref={fileInputRef}
                type="file"
                multiple
                hidden
                onChange={(event) => {
                  const picked = Array.from(event.target.files ?? []);
                  event.target.value = "";
                  void uploadFiles(picked);
                }}
              />
            </div>

            {fileTransfers.length > 0 && (
              <div className="file-transfers">
                {fileTransfers.map((transfer) => {
                  const percent =
                    transfer.total > 0
                      ? Math.min(
                          100,
                          Math.round((transfer.done / transfer.total) * 100),
                        )
                      : 0;
                  return (
                    <div
                      key={transfer.id}
                      className={`file-transfer ${transfer.state}`}
                    >
                      <span className="file-transfer-name">
                        {transfer.direction === "up" ? "↑" : "↓"} {transfer.name}
                      </span>
                      <progress value={transfer.done} max={transfer.total || 1} />
                      <span className="file-transfer-state">
                        {transfer.state === "error"
                          ? transfer.error || "Error"
                          : transfer.state === "done"
                            ? "Done"
                            : `${percent}%`}
                      </span>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {signInOpen && !ended && (
          <div
            className="signin-panel"
            role="dialog"
            aria-label="Windows sign-in"
            onMouseDown={(event) => event.stopPropagation()}
            onKeyDown={(event) => {
              // Keep panel typing away from the remote desktop.
              event.stopPropagation();
              if (event.key === "Escape") {
                closeSignIn();
              } else if (
                event.key === "Enter" &&
                event.target instanceof HTMLInputElement &&
                event.target.type !== "checkbox"
              ) {
                event.preventDefault();
                sendLogin();
              }
            }}
          >
            <div className="signin-head">
              <ShieldCheck size={15} />
              <strong>Windows sign-in</strong>
              <button
                type="button"
                className="icon-button signin-close"
                onClick={closeSignIn}
                aria-label="Close the sign-in panel"
              >
                <X size={14} />
              </button>
            </div>

            <label className="signin-field">
              <span>Account</span>
              <div className="input-shell compact">
                <input
                  value={loginUser}
                  onChange={(event) => setLoginUser(event.target.value)}
                  autoComplete="username"
                  spellCheck={false}
                  placeholder="DOMAIN\user or user@domain"
                />
              </div>
            </label>

            <label className="signin-field">
              <span>Password</span>
              <div className="input-shell compact">
                <input
                  type={showLoginPassword ? "text" : "password"}
                  value={loginPassword}
                  onChange={(event) => setLoginPassword(event.target.value)}
                  autoComplete="current-password"
                  placeholder="Windows password"
                />
                <button
                  type="button"
                  className="input-action"
                  onClick={() => setShowLoginPassword((shown) => !shown)}
                  title={showLoginPassword ? "Hide the password" : "Show the password"}
                >
                  {showLoginPassword ? <EyeOff size={14} /> : <Eye size={14} />}
                </button>
              </div>
            </label>

            <div className="signin-options">
              <label>
                <input
                  type="checkbox"
                  checked={rememberLogin}
                  onChange={(event) => setRememberLogin(event.target.checked)}
                />
                Remember on this PC
              </label>
            </div>

            <div className="signin-actions">
              <button
                type="button"
                className="button primary small"
                onClick={sendLogin}
              >
                Sign in
              </button>
            </div>

            <p className="signin-note">
              {loginStatus ??
                (secureLogin
                  ? "The saved account signs in automatically. If it is missing or rejected, enter the account and password here."
                  : "The host is not running the rDesk Windows service, so it cannot reach the sign-in or lock screen. This panel types into the focused field on the current desktop.")}
            </p>
          </div>
        )}

        {!frameReady && (
          <div className="stage-loading">
            <Loader2 size={28} className="spin" />
            <strong>Waiting for the first frame…</strong>
            <span>The host is starting its screen capture.</span>
          </div>
        )}

        {phase === "live" &&
          stats.inputEnabled &&
          !focused &&
          !ended &&
          frameReady && (
            <div className="focus-hint">
              <Keyboard size={16} />
              Click the remote screen to send keyboard and mouse input
            </div>
          )}

        {phase === "live" && !ended && (viewOnly || !stats.inputEnabled) && (
          <div className="view-only-banner">
            <EyeOff size={15} />
            {viewOnly
              ? "View-only mode — mouse and keyboard input is not sent to the remote."
              : "The host has disabled remote input. You are in view-only mode."}
          </div>
        )}

        {mobile && zoomPercent !== 100 && (
          <button
            type="button"
            className="viewer-zoom-reset"
            onClick={resetViewport}
            onTouchStart={(event) => event.stopPropagation()}
          >
            {zoomPercent}% · Reset zoom
          </button>
        )}
      </div>

      {mobile && inputAllowed && (
        <div className="viewer-mobile-toolbar">
          {STICKY_MODIFIERS.map((modifier) => (
            <button
              key={modifier.id}
              type="button"
              className={`mobile-mod ${
                stickyModifiers[modifier.id] ? "active" : ""
              }`}
              onClick={() => toggleStickyModifier(modifier.id)}
            >
              {modifier.label}
            </button>
          ))}
          <button
            type="button"
            className={`mobile-mod ${mobileKeyboardOpen ? "active" : ""}`}
            onClick={() => setMobileKeyboardOpen((open) => !open)}
          >
            {mobileKeyboardOpen ? "Hide keys" : "Keys"}
          </button>
        </div>
      )}

      {mobile && inputAllowed && mobileKeyboardOpen && (
        <div className="viewer-mobile-keyboard">
          <div className="mobile-key-row">
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("Escape", "Escape")}
            >
              Esc
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("Tab", "Tab")}
            >
              Tab
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("Backspace", "Backspace")}
            >
              ⌫
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("Delete", "Delete")}
            >
              Del
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("Enter", "Enter")}
            >
              ⏎
            </button>
          </div>
          {(mobileSymbols ? KEYBOARD_SYMBOLS : KEYBOARD_LETTERS).map(
            (row, rowIndex) => (
              <div
                className="mobile-key-row"
                key={`${mobileSymbols ? "symbols" : "letters"}-${rowIndex}`}
              >
                {row.map((ch) => (
                  <button
                    key={ch}
                    type="button"
                    className="mobile-key"
                    onClick={() => typeRemoteChar(ch)}
                  >
                    {ch}
                  </button>
                ))}
              </div>
            ),
          )}
          <div className="mobile-key-row">
            <button
              type="button"
              className="mobile-key wide"
              onClick={() => setMobileSymbols((symbols) => !symbols)}
            >
              {mobileSymbols ? "ABC" : "?123"}
            </button>
            <button
              type="button"
              className="mobile-key wide"
              onClick={() => typeRemoteChar(" ")}
            >
              Space
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("ArrowLeft", "ArrowLeft")}
            >
              ←
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("ArrowUp", "ArrowUp")}
            >
              ↑
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("ArrowDown", "ArrowDown")}
            >
              ↓
            </button>
            <button
              type="button"
              className="mobile-key"
              onClick={() => tapRemoteKey("ArrowRight", "ArrowRight")}
            >
              →
            </button>
          </div>
        </div>
      )}

      <footer className="viewer-statusbar">
        <div>
          <span>{formatResolution(stats.width, stats.height)}</span>
          <span className="dot-sep">·</span>
          <span>
            {videoCodec
              ? "H.264 stream"
              : quality === "auto"
                ? `Adaptive · ${qualityMeta.label} stream`
                : `${qualityMeta.label} stream`}
          </span>
          <span className="dot-sep">·</span>
          <span
            title={`Host capture ${Math.round(stats.captureMs)} ms · encode ${Math.round(stats.encodeMs)} ms`}
          >
            {Math.round(stats.fps)} fps
          </span>
          <span className="dot-sep">·</span>
          <span>{formatRate(stats.kbps)}</span>
        </div>
        <div className="viewer-status-right">
          <div className="viewer-status-meta">
            {viewOnly && (
              <>
                <span className="viewer-viewonly-pill">
                  <EyeOff size={10} /> View only
                </span>
                <span className="dot-sep">·</span>
              </>
            )}
            {latency !== null && (
              <>
                <span>{latency} ms</span>
                <span className="dot-sep">·</span>
              </>
            )}
            {session.hostVersion && (
              <>
                <span title="Host rDesk version">
                  {formatAppVersion(session.hostVersion)}
                </span>
                <span className="dot-sep">·</span>
              </>
            )}
            <span>Session {session.sessionId.slice(0, 8)}</span>
            <span className="dot-sep">·</span>
            <span>{session.peerAddr.includes("via relay") ? "Relay" : "Direct"}</span>
          </div>
          <button
            type="button"
            className={`viewer-menu-button ${fullscreen ? "active" : ""}`}
            onClick={toggleFullscreen}
            title={fullscreen ? "Exit fullscreen (Esc)" : "Go fullscreen (F11)"}
            aria-pressed={fullscreen}
          >
            {fullscreen ? <Shrink size={13} /> : <Fullscreen size={13} />}
            <span>{fullscreen ? "Exit fullscreen" : "Fullscreen"}</span>
          </button>
          <div className="viewer-menu-wrap" ref={menuRef}>
            <button
              type="button"
              className={`viewer-menu-button ${menuOpen ? "active" : ""}`}
              onClick={() => setMenuOpen((open) => !open)}
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              title="Viewer controls"
            >
              <Settings2 size={13} />
              <span>Controls</span>
              <ChevronUp size={12} />
            </button>
            {menuOpen && (
              <div className="viewer-menu" role="menu">
                <div
                  className="viewer-menu-row"
                  title="Stop sending mouse and keyboard input to the remote"
                >
                  <span>View only</span>
                  <Switch
                    checked={viewOnly}
                    label="View only — do not send mouse or keyboard input"
                    onChange={(next) => onViewOnlyChange?.(next)}
                  />
                </div>
                <div className="viewer-menu-sep" />
                {inputAllowed && (
                  <button
                    type="button"
                    className="viewer-menu-item"
                    role="menuitem"
                    onClick={() => {
                      setMenuOpen(false);
                      handleSignInAction();
                    }}
                  >
                    <KeyRound size={14} />
                    <span>{signInOpen ? "Close sign-in" : "Sign in"}</span>
                  </button>
                )}
                {sasSupported && inputAllowed && (
                  <button
                    type="button"
                    className="viewer-menu-item"
                    role="menuitem"
                    onClick={() => {
                      setMenuOpen(false);
                      sendSas();
                    }}
                  >
                    <Keyboard size={14} />
                    <span>Ctrl+Alt+Del</span>
                  </button>
                )}
                <button
                  type="button"
                  className="viewer-menu-item"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    if (filesOpen) setFilesOpen(false);
                    else openFiles();
                  }}
                >
                  <Folder size={14} />
                  <span>{filesOpen ? "Close files" : "Files"}</span>
                </button>
                <div className="viewer-menu-sep" />
                <label className="viewer-menu-row">
                  <span>Quality</span>
                  <select
                    value={quality}
                    disabled={!!videoCodec}
                    onChange={(event) =>
                      chooseQuality(event.target.value as QualityChoice)
                    }
                    title={
                      videoCodec
                        ? "Hardware H.264 uses the native display size and the session's starting quality"
                        : quality === "auto"
                          ? `Adaptive is using ${qualityMeta.label.toLowerCase()} right now`
                          : qualityMeta.hint
                    }
                  >
                    <option value="auto">Adaptive — {PRESETS[autoPreset].label}</option>
                    {Object.entries(PRESETS).map(([id, item]) => (
                      <option key={id} value={id}>
                        {item.label} · {item.fps} fps
                      </option>
                    ))}
                  </select>
                </label>
                {displays.length > 1 && (
                  <>
                    <div className="viewer-menu-sep" />
                    <label className="viewer-menu-row">
                      <span>Display</span>
                      <select
                        value={selectedDisplay ?? ""}
                        onChange={(event) =>
                          selectDisplay(Number(event.target.value))
                        }
                        title="Choose which host display to view"
                      >
                        {displays.map((display) => (
                          <option key={display.index} value={display.index}>
                            {remoteDisplayLabel(display)}
                          </option>
                        ))}
                      </select>
                    </label>
                  </>
                )}
                <div className="viewer-menu-sep" />
                <button
                  type="button"
                  className="viewer-menu-item"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    setMaximized((value) => !value);
                  }}
                >
                  {maximized ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
                  <span>{maximized ? "Restore app chrome" : "Maximize remote"}</span>
                </button>
                <button
                  type="button"
                  className="viewer-menu-item"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    toggleFullscreen();
                  }}
                >
                  {fullscreen ? <Shrink size={14} /> : <Fullscreen size={14} />}
                  <span>{fullscreen ? "Exit fullscreen" : "Fullscreen"}</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </footer>

      {phase === "connecting" && !ended && !reconnecting && (
        <div className="viewer-overlay">
          <div className="connecting-card">
            <div className="connecting-icon">
              <Loader2 size={26} className="spin" />
            </div>
            <h2>Opening secure session</h2>
            <p>
              Authenticated with <strong>{hostname}</strong>. Waiting for the encrypted
              screen stream to start.
            </p>
            <div className="connecting-detail">
              <span className="status-dot online" />
              Access granted
              <span className="dot-sep">·</span>
              AES-256-GCM
            </div>
            <button className="button secondary" onClick={closeViewer}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {reconnecting && (
        <div className="viewer-overlay">
          <div className="connecting-card">
            <div className="connecting-icon">
              <Loader2 size={26} className="spin" />
            </div>
            <h2>Connection lost</h2>
            <p>
              Reconnecting to <strong>{hostname}</strong> after the remote
              service restart…
            </p>
            <div className="connecting-detail">
              <span className="status-dot offline" />
              Retrying with the same credentials
            </div>
            <button className="button secondary" onClick={closeViewer}>
              Cancel
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
