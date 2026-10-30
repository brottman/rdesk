import { useCallback, useEffect, useRef, useState } from "react";
import {
  Eye,
  EyeOff,
  KeyRound,
  Keyboard,
  Loader2,
  ShieldCheck,
  Video,
  WifiOff,
  X,
} from "lucide-react";
import { api, errorText } from "../lib/api";
import {
  PRESETS,
  formatRate,
  formatResolution,
  presetId,
  type ConnectInfo,
  type PresetId,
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

const MOUSE_BUTTONS: Record<number, string> = {
  0: "left",
  1: "middle",
  2: "right",
  3: "back",
  4: "forward",
};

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
}: {
  session: ConnectInfo;
  onClose: () => void;
  active?: boolean;
  reconnecting?: boolean;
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
  const [fitSupported, setFitSupported] = useState(false);
  const [quality, setQuality] = useState<QualityChoice>("auto");
  const [autoPreset, setAutoPreset] = useState<PresetId>(presetId(session.preset));
  const [secureLogin, setSecureLogin] = useState(false);
  const [sasSupported, setSasSupported] = useState(false);
  const [signInOpen, setSignInOpen] = useState(false);
  const [loginUser, setLoginUser] = useState("");
  const [loginPassword, setLoginPassword] = useState("");
  const [showLoginPassword, setShowLoginPassword] = useState(false);
  const [rememberLogin, setRememberLogin] = useState(true);
  const [sasFirst, setSasFirst] = useState(false);
  const [loginStatus, setLoginStatus] = useState<string | null>(null);
  const [unlockFirst, setUnlockFirst] = useState(true);
  const [videoCodec, setVideoCodec] = useState("");
  const [videoAcceleration, setVideoAcceleration] = useState<"hardware" | "software">(
    "hardware",
  );
  const videoAccelerationRef = useRef<"hardware" | "software">("hardware");

  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const aliveRef = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active;
  const endedRef = useRef(false);
  const frameReadyRef = useRef(false);
  const pendingFramesRef = useRef<Blob[]>([]);
  const partialModeRef = useRef(false);
  const decodingRef = useRef(false);
  const videoDecoderRef = useRef<VideoDecoder | null>(null);
  const videoModeRef = useRef(false);
  const videoGenerationRef = useRef(0);
  const videoRequestedRef = useRef(true);
  const awaitingKeyframeRef = useRef(true);
  const lastVideoPtsRef = useRef(0);
  const lastRawPtsRef = useRef(0);
  const videoChainRef = useRef<Promise<void>>(Promise.resolve());
  const videoStatsRef = useRef({ rx: 0, dec: 0, out: 0, skip: 0, back: 0 });
  const renderChainRef = useRef<Promise<void>>(Promise.resolve());
  const debugFramesRef = useRef<{ at: number; data: string }[]>([]);
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const pointerRafRef = useRef<number | null>(null);
  const pressedKeysRef = useRef(new Map<string, { key: string }>());
  const pressedButtonsRef = useRef(new Set<string>());
  const inputAllowedRef = useRef(false);
  const autoPresetRef = useRef<PresetId>(presetId(session.preset));
  const qualityRef = useRef<QualityChoice>("auto");
  qualityRef.current = quality;
  // Highest rung Adaptive may climb back to after it has had to step down for
  // host-side speed. Prevents a step-up/step-down oscillation every 15 s.
  const autoCeilingRef = useRef(PRESET_ORDER.length - 1);
  const hostFpsRef = useRef(0);
  const savedLoginRef = useRef(false);
  const wasSecureRef = useRef(false);
  const autoStatsRef = useRef<AutoStats>({
    received: 0,
    dropped: 0,
    decodeMs: 0,
    lastChange: 0,
  });
  const canvasLayoutRef = useRef({ stageWidth: 0, stageHeight: 0, width: 0, height: 0 });

  const inputAllowed =
    phase === "live" && !ended && !reconnecting && stats.inputEnabled;
  inputAllowedRef.current = inputAllowed;

  const phaseRef = useRef(phase);
  phaseRef.current = phase;
  const fitSupportedRef = useRef(fitSupported);
  fitSupportedRef.current = fitSupported;
  const fitTimerRef = useRef<number | null>(null);
  const lastFitRef = useRef<{ width: number; height: number; ratio: number } | null>(null);

  const sendJson = useCallback((payload: unknown) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
    }
  }, []);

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

  // Tells the host how much room the remote screen actually has, so it can
  // switch the shared display to a matching mode instead of streaming a larger
  // desktop that the canvas has to scale down. The canvas now fills the stage,
  // so this is the full stage size.
  const requestFit = useCallback(() => {
    const stage = stageRef.current;
    if (!stage || phaseRef.current !== "live" || !fitSupportedRef.current) return;
    const width = stage.clientWidth;
    const height = stage.clientHeight;
    if (width < 320 || height < 240) return;
    const ratio = window.devicePixelRatio || 1;
    const last = lastFitRef.current;
    if (
      last &&
      last.ratio === ratio &&
      Math.abs(last.width - width) < 24 &&
      Math.abs(last.height - height) < 24
    ) {
      return;
    }
    lastFitRef.current = { width, height, ratio };
    sendJson({
      t: "fit_display",
      width: Math.round(width * ratio),
      height: Math.round(height * ratio),
    });
  }, [sendJson]);

  const releaseRemoteInput = useCallback(() => {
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
  }, [sendJson]);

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
      return;
    }
    canvasLayoutRef.current = { stageWidth, stageHeight, width, height };

    const scale = Math.min(stageWidth / width, stageHeight / height);
    canvas.style.width = `${Math.max(1, Math.round(width * scale))}px`;
    canvas.style.height = `${Math.max(1, Math.round(height * scale))}px`;
  }, []);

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
          hardwareAcceleration:
            videoAccelerationRef.current === "hardware"
              ? "prefer-hardware"
              : "prefer-software",
        });
        videoDecoderRef.current = decoder;
        videoModeRef.current = true;
        awaitingKeyframeRef.current = true;
        lastVideoPtsRef.current = 0;
        lastRawPtsRef.current = 0;
        reportVideoIssue(`H.264 decoder started (${videoAccelerationRef.current})`, true);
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

  /** Switches between the hardware H.264 stream and the JPEG crop stream. */
  const toggleVideoCodec = useCallback(() => {
    if (videoRequestedRef.current) {
      reportVideoIssue("switched the codec to JPEG", true);
      sendJpegFallback();
      return;
    }
    reportVideoIssue("switched the codec to H.264", true);
    videoRequestedRef.current = true;
    pendingFramesRef.current = [];
    lastVideoPtsRef.current = 0;
    const next =
      qualityRef.current === "auto" ? autoPresetRef.current : qualityRef.current;
    sendPresetStart(next, true);
  }, [reportVideoIssue, sendJpegFallback, sendPresetStart]);

  /**
   * Restarts the H.264 decoder with the other acceleration mode and asks the
   * host for a keyframe. Software decode isolates a GPU decoder bug from a
   * corrupt encoded stream.
   */
  const toggleVideoAcceleration = useCallback(() => {
    const next = videoAccelerationRef.current === "hardware" ? "software" : "hardware";
    videoAccelerationRef.current = next;
    setVideoAcceleration(next);
    if (!videoCodec || !videoModeRef.current) return;
    startVideoDecoder(videoCodec);
    pendingFramesRef.current = [];
    sendJson({ t: "request_keyframe" });
  }, [sendJson, startVideoDecoder, videoCodec]);

  /** Writes the recent viewer canvas snapshots to disk for diagnosis. */
  const saveSmearFrames = useCallback(() => {
    const frames = debugFramesRef.current;
    if (!frames.length) {
      setLoginStatus("No H.264 frames captured yet.");
      return;
    }
    api
      .saveDebugFrames(
        frames.map((frame) => frame.data),
        frames.map((frame) => frame.at),
      )
      .then((message) => setLoginStatus(message))
      .catch((err) => setLoginStatus(errorText(err)));
  }, []);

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
          fitDisplay?: boolean;
          secureLogin?: boolean;
          sas?: boolean;
          secure?: boolean;
          fps?: number;
          kbps?: number;
          captureMs?: number;
          encodeMs?: number;
          shape?: string;
          ms?: number;
          message?: string;
          reason?: string;
        };
        switch (message.type) {
          case "hello":
            if (message.hostname) setHostname(message.hostname);
            setFitSupported(!!message.fitDisplay);
            setSecureLogin(!!message.secureLogin);
            setSasSupported(!!message.sas);
            setStats((current) => ({
              ...current,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
            }));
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
  }, [enqueueFrame, handleVideoFrame, releaseRemoteInput, reportVideoIssue, session.wsUrl, startVideoDecoder, stopVideoDecoder]);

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

  // Keep a short rolling record of what the canvas actually shows. The user
  // presses "Save smear" after seeing the artifact; the last few seconds are
  // written to disk for inspection.
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (!videoModeRef.current) return;
      const canvas = canvasRef.current;
      if (!canvas || canvas.width === 0) return;
      const snapshot = document.createElement("canvas");
      snapshot.width = 800;
      snapshot.height = 450;
      const context = snapshot.getContext("2d");
      if (!context) return;
      context.drawImage(canvas, 0, 0, 800, 450);
      const data = snapshot.toDataURL("image/jpeg", 0.75).split(",")[1];
      if (!data) return;
      const list = debugFramesRef.current;
      list.push({ at: Date.now(), data });
      if (list.length > 50) list.shift();
    }, 120);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    if (!ended) return;
    stopVideoDecoder();
    releaseRemoteInput();
    wsRef.current?.close();
  }, [ended, releaseRemoteInput, stopVideoDecoder]);

  useEffect(() => {
    if (wasSecureRef.current && !stats.secure && signInOpen) {
      setSignInOpen(false);
      setLoginPassword("");
      setShowLoginPassword(false);
      setLoginStatus(null);
    }
    wasSecureRef.current = stats.secure;
  }, [signInOpen, stats.secure]);

  useEffect(() => () => stopVideoDecoder(), [stopVideoDecoder]);

  // The Windows sign-in fields are filled from the DPAPI store for this host
  // only when the panel opens, so the plaintext password is not kept in the
  // webview for the whole session.
  useEffect(() => {
    if (!signInOpen || !session.hostId) return;
    let cancelled = false;
    api
      .getDeviceLogin(session.hostId)
      .then((saved) => {
        if (cancelled || !saved) return;
        setLoginUser(saved.username);
        setLoginPassword(saved.password);
        setRememberLogin(true);
        savedLoginRef.current = true;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [signInOpen, session.hostId]);

  useEffect(() => {
    if (!inputAllowed) {
      setSignInOpen(false);
      setLoginPassword("");
    }
  }, [inputAllowed]);

  // Re-negotiate the remote resolution when the window, tab strip or
  // fullscreen state changes the space available to the canvas.
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const schedule = () => {
      fitCanvas();
      if (fitTimerRef.current !== null) window.clearTimeout(fitTimerRef.current);
      fitTimerRef.current = window.setTimeout(() => {
        fitTimerRef.current = null;
        requestFit();
      }, 350);
    };
    const observer = new ResizeObserver(schedule);
    observer.observe(stage);
    return () => {
      observer.disconnect();
      if (fitTimerRef.current !== null) window.clearTimeout(fitTimerRef.current);
    };
  }, [fitCanvas, requestFit]);

  useEffect(() => {
    if (phase !== "live" || !fitSupported) return;
    const timer = window.setTimeout(requestFit, 250);
    return () => window.clearTimeout(timer);
  }, [phase, requestFit, fitSupported]);

  // Moving the window to a display with different scaling changes the physical
  // size without changing the CSS size, so watch devicePixelRatio as well.
  useEffect(() => {
    let query: MediaQueryList | null = null;
    function onChange() {
      listen();
      requestFit();
    }
    function listen() {
      query?.removeEventListener("change", onChange);
      query = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
      query.addEventListener("change", onChange);
    }
    listen();
    return () => query?.removeEventListener("change", onChange);
  }, [requestFit]);

  useEffect(() => {
    if (!stats.inputEnabled) releaseRemoteInput();
  }, [stats.inputEnabled, releaseRemoteInput]);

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

  function onMouseMove(event: React.MouseEvent<HTMLCanvasElement>) {
    if (!inputAllowed) return;
    const point = mapPoint(event.clientX, event.clientY);
    if (!point) return;
    lastPointerRef.current = point;
    if (pointerRafRef.current === null) {
      pointerRafRef.current = requestAnimationFrame(() => {
        pointerRafRef.current = null;
        const latest = lastPointerRef.current;
        if (latest) sendJson({ t: "pointer", ...latest });
      });
    }
  }

  function onMouseDown(event: React.MouseEvent<HTMLCanvasElement>) {
    stageRef.current?.focus();
    if (!inputAllowed) return;
    const button = MOUSE_BUTTONS[event.button];
    const point = mapPoint(event.clientX, event.clientY);
    if (!button || !point) return;
    event.preventDefault();
    lastPointerRef.current = point;
    pressedButtonsRef.current.add(button);
    sendJson({ t: "button", button, down: true, ...point });
  }

  function onMouseUp(event: React.MouseEvent<HTMLCanvasElement>) {
    if (!inputAllowed) return;
    const button = MOUSE_BUTTONS[event.button];
    if (!button) return;
    const point =
      mapPoint(event.clientX, event.clientY) ??
      lastPointerRef.current ?? { x: 0.5, y: 0.5 };
    event.preventDefault();
    pressedButtonsRef.current.delete(button);
    sendJson({ t: "button", button, down: false, ...point });
  }

  function fromViewerControls(target: EventTarget) {
    return (
      target instanceof HTMLElement &&
      !!target.closest(".viewer-toolbar, .signin-panel")
    );
  }

  function onKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (fromViewerControls(event.target)) return;
    if (!inputAllowed) return;
    if (event.code === "F12") return;
    if (event.code === "Escape" && fullscreen) return;
    event.preventDefault();
    event.stopPropagation();
    pressedKeysRef.current.set(event.code, { key: event.key });
    sendJson({
      t: "key",
      code: event.code,
      key: event.key,
      down: true,
      mods: {
        ctrl: event.ctrlKey,
        alt: event.altKey,
        shift: event.shiftKey,
        meta: event.metaKey,
      },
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
    sendJson({
      t: "key",
      code: event.code,
      key: pressed.key,
      down: false,
      mods: {
        ctrl: event.ctrlKey,
        alt: event.altKey,
        shift: event.shiftKey,
        meta: event.metaKey,
      },
      repeat: false,
    });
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
  const sendLogin = useCallback(
    (mode: "full" | "account" | "password") => {
      if (!inputAllowedRef.current) return;
      const username = loginUser.trim();
      const password = loginPassword;
      if (mode === "account" && !username) {
        setLoginStatus("Enter the Windows account name first.");
        return;
      }
      if (mode !== "account" && !password) {
        setLoginStatus("Enter the Windows password first.");
        return;
      }

      const persist = () => {
        if (!session.hostId) return;
        if (rememberLogin) {
          api
            .saveDeviceLogin(session.hostId, username, password)
            .then(() => {
              savedLoginRef.current = true;
            })
            .catch((error) => setLoginStatus(errorText(error)));
        } else if (savedLoginRef.current) {
          savedLoginRef.current = false;
          api.forgetDeviceLogin(session.hostId).catch(() => undefined);
        }
      };

      const withSas = sasFirst && sasSupported;
      const dismissLock = secureLogin && unlockFirst;
      sendJson({
        t: "login",
        username: mode === "password" ? "" : username,
        password: mode === "account" ? "" : password,
        submit: mode !== "account",
        sas: withSas,
        dismissLock,
      });
      if (mode === "account") {
        setLoginStatus("Typing the account name…");
      } else if (withSas) {
        setLoginStatus("Sending Ctrl+Alt+Del, then signing in…");
      } else if (mode === "password" && dismissLock) {
        setLoginStatus("Swiping up the lock screen, then signing in…");
      } else {
        setLoginStatus("Signing in on the remote desktop…");
      }
      if (mode !== "account") persist();
    },
    [
      loginPassword,
      loginUser,
      rememberLogin,
      sasFirst,
      sasSupported,
      secureLogin,
      sendJson,
      session.hostId,
      unlockFirst,
    ],
  );

  function closeSignIn() {
    setSignInOpen(false);
    setLoginPassword("");
    setShowLoginPassword(false);
    setLoginStatus(null);
  }

  function closeViewer() {
    releaseRemoteInput();
    wsRef.current?.close();
    onClose();
  }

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
          onContextMenu={(event) => event.preventDefault()}
        />

        <div
          className="viewer-toolbar"
          onMouseDown={(event) => event.stopPropagation()}
        >
          {inputAllowed && (
            <button
              type="button"
              className={`viewer-tool ${signInOpen ? "active" : ""}`}
              onClick={() => {
                if (signInOpen) {
                  closeSignIn();
                } else {
                  setSignInOpen(true);
                  setLoginStatus(null);
                }
              }}
              title="Type account and password into the remote screen"
            >
              <KeyRound size={14} />
              Sign in
            </button>
          )}
          {sasSupported && inputAllowed && (
            <button
              type="button"
              className="viewer-tool"
              onClick={sendSas}
              title="Send Ctrl+Alt+Del to the remote machine. At the lock screen this shows the sign-in/security options; on the desktop it opens the Ctrl+Alt+Del menu."
            >
              Ctrl+Alt+Del
            </button>
          )}
          <div className="viewer-quality">
            <label htmlFor="viewer-quality-select">Quality</label>
            <select
              id="viewer-quality-select"
              value={quality}
              disabled={!!videoCodec}
              onChange={(event) => chooseQuality(event.target.value as QualityChoice)}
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
          </div>
          <button
            type="button"
            className={`viewer-tool ${videoCodec ? "active" : ""}`}
            onClick={toggleVideoCodec}
            disabled={!!ended}
            title={
              videoCodec
                ? "Hardware H.264 is active. Switch to JPEG to see whether an artifact is codec-specific."
                : "Switch to the hardware H.264 stream."
            }
          >
            <Video size={14} />
            {videoCodec ? "Use JPEG" : "Use H.264"}
          </button>
          {videoCodec && (
            <button
              type="button"
              className="viewer-tool"
              onClick={toggleVideoAcceleration}
              disabled={!!ended}
              title={
                videoAcceleration === "hardware"
                  ? "H.264 is decoding on the GPU. Switch to software decode to test the decoder against the encoded stream."
                  : "H.264 is decoding in software. Switch back to the GPU decoder."
              }
            >
              {videoAcceleration === "hardware" ? "Use SW decode" : "Use HW decode"}
            </button>
          )}
          {videoCodec && (
            <button
              type="button"
              className="viewer-tool"
              onClick={saveSmearFrames}
              disabled={!!ended}
              title="Save the last few seconds of the viewer canvas to a temp folder for diagnosis."
            >
              Save smear
            </button>
          )}
        </div>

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
                sendLogin("full");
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
              <label className={sasSupported ? "" : "disabled"}>
                <input
                  type="checkbox"
                  checked={sasFirst && sasSupported}
                  disabled={!sasSupported}
                  onChange={(event) => setSasFirst(event.target.checked)}
                />
                Press Ctrl+Alt+Del first
              </label>
              {secureLogin && (
                <label className={sasFirst && sasSupported ? "disabled" : ""}>
                  <input
                    type="checkbox"
                    checked={unlockFirst}
                    disabled={sasFirst && sasSupported}
                    onChange={(event) => setUnlockFirst(event.target.checked)}
                  />
                  Swipe up the lock screen first
                </label>
              )}
            </div>

            <div className="signin-actions">
              <button
                type="button"
                className="button primary small"
                onClick={() => sendLogin("full")}
              >
                Sign in
              </button>
              <button
                type="button"
                className="button secondary small"
                onClick={() => sendLogin("account")}
              >
                Account only
              </button>
              <button
                type="button"
                className="button secondary small"
                onClick={() => sendLogin("password")}
              >
                Password only
              </button>
            </div>

            <p className="signin-note">
              {loginStatus ??
                (secureLogin
                  ? "The service host swipes up the lock screen, clears the password field, and signs in. Use Password only for the current user tile, or Sign in for an account and password form."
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

        {phase === "live" && !stats.inputEnabled && !ended && (
          <div className="view-only-banner">
            <WifiOff size={15} />
            The host has disabled remote input. You are in view-only mode.
          </div>
        )}

        {phase === "live" && focused && inputAllowed && (
          <div className="control-indicator">
            <span className="pulse-dot" />
            Input captured
          </div>
        )}
      </div>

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
        <div>
          {latency !== null && (
            <>
              <span>{latency} ms</span>
              <span className="dot-sep">·</span>
            </>
          )}
          <span>Session {session.sessionId.slice(0, 8)}</span>
          <span className="dot-sep">·</span>
          <span>{session.peerAddr.includes("via relay") ? "Relay" : "Direct"}</span>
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
