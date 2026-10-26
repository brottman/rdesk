import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  Keyboard,
  Loader2,
  LockKeyhole,
  Maximize2,
  Minimize2,
  Monitor,
  MousePointer2,
  PhoneOff,
  RefreshCw,
  WifiOff,
} from "lucide-react";
import {
  PRESETS,
  formatRate,
  formatResolution,
  presetId,
  type ConnectInfo,
  type PresetId,
} from "../lib/types";

interface ViewerStats {
  fps: number;
  kbps: number;
  width: number;
  height: number;
  inputEnabled: boolean;
}

const MOUSE_BUTTONS: Record<number, string> = {
  0: "left",
  1: "middle",
  2: "right",
  3: "back",
  4: "forward",
};

export function ViewerPage({
  session,
  endedReason,
  onClose,
  onBack,
  active = true,
}: {
  session: ConnectInfo;
  endedReason: string | null;
  onClose: () => void;
  onBack?: () => void;
  active?: boolean;
}) {
  const [phase, setPhase] = useState<"connecting" | "live">("connecting");
  const [hostname, setHostname] = useState(session.hostname);
  const [monitor, setMonitor] = useState(session.monitor);
  const [stats, setStats] = useState<ViewerStats>({
    fps: 0,
    kbps: 0,
    width: session.width,
    height: session.height,
    inputEnabled: session.inputEnabled,
  });
  const [latency, setLatency] = useState<number | null>(null);
  const [quality, setQuality] = useState<PresetId>(presetId(session.preset));
  const [controlWanted, setControlWanted] = useState(true);
  const [focused, setFocused] = useState(false);
  const [frameReady, setFrameReady] = useState(false);
  const [ended, setEnded] = useState<string | null>(null);
  const [fullscreen, setFullscreen] = useState(false);

  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const aliveRef = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active;
  const endedRef = useRef(false);
  const frameReadyRef = useRef(false);
  const pendingFrameRef = useRef<Blob | null>(null);
  const decodingRef = useRef(false);
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const pointerRafRef = useRef<number | null>(null);
  const pressedKeysRef = useRef(new Map<string, { key: string }>());
  const pressedButtonsRef = useRef(new Set<string>());
  const inputAllowedRef = useRef(false);

  const inputAllowed =
    phase === "live" &&
    !ended &&
    controlWanted &&
    stats.inputEnabled;
  inputAllowedRef.current = inputAllowed;

  const sendJson = useCallback((payload: unknown) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
    }
  }, []);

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

  const decodeNext = useCallback(async () => {
    if (decodingRef.current) return;
    const blob = pendingFrameRef.current;
    if (!blob) return;
    pendingFrameRef.current = null;
    decodingRef.current = true;
    try {
      const bitmap = await createImageBitmap(blob);
      const canvas = canvasRef.current;
      if (canvas && aliveRef.current) {
        if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
        if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
        const context = canvas.getContext("2d", { alpha: false });
        context?.drawImage(bitmap, 0, 0);
        if (!frameReadyRef.current) {
          frameReadyRef.current = true;
          setFrameReady(true);
        }
      }
      bitmap.close();
    } catch {
      // A truncated frame can be skipped; the next one will replace it.
    } finally {
      decodingRef.current = false;
      if (pendingFrameRef.current) void decodeNext();
    }
  }, []);

  const enqueueFrame = useCallback(
    (blob: Blob) => {
      pendingFrameRef.current = blob;
      void decodeNext();
    },
    [decodeNext],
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
        if (!activeRef.current) return;
        enqueueFrame(event.data);
        return;
      }
      if (typeof event.data !== "string") return;
      try {
        const message = JSON.parse(event.data) as {
          type: string;
          hostname?: string;
          monitor?: string;
          width?: number;
          height?: number;
          fps?: number;
          kbps?: number;
          inputEnabled?: boolean;
          enabled?: boolean;
          ms?: number;
          message?: string;
          reason?: string;
        };
        switch (message.type) {
          case "hello":
            if (message.hostname) setHostname(message.hostname);
            if (message.monitor) setMonitor(message.monitor);
            setStats((current) => ({
              ...current,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
            }));
            break;
          case "stats":
            setStats((current) => ({
              fps: message.fps ?? current.fps,
              kbps: message.kbps ?? current.kbps,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
            }));
            break;
          case "input_state":
            setStats((current) => ({
              ...current,
              inputEnabled: !!message.enabled,
            }));
            break;
          case "latency":
            setLatency(message.ms ?? null);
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
  }, [enqueueFrame, releaseRemoteInput, session.wsUrl]);

  useEffect(() => {
    if (!endedReason) return;
    endedRef.current = true;
    setEnded(endedReason);
    releaseRemoteInput();
  }, [endedReason, releaseRemoteInput]);

  useEffect(() => {
    if (ended) {
      releaseRemoteInput();
      setFocused(false);
    }
  }, [ended, releaseRemoteInput]);

  useEffect(() => {
    if (!stats.inputEnabled) releaseRemoteInput();
  }, [stats.inputEnabled, releaseRemoteInput]);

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

  function onKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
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

  function changeQuality(next: PresetId) {
    setQuality(next);
    const preset = PRESETS[next];
    sendJson({
      t: "start",
      fps: preset.fps,
      quality: preset.quality,
      maxWidth: preset.maxWidth,
      name: "",
    });
  }

  async function toggleFullscreen() {
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
      } else {
        await rootRef.current?.requestFullscreen();
      }
    } catch {
      // Some embedded webviews refuse fullscreen; the rest of the UI still works.
    }
  }

  function closeViewer() {
    releaseRemoteInput();
    wsRef.current?.close();
    onClose();
  }

  function goBack() {
    if (onBack) onBack();
    else closeViewer();
  }

  const qualityMeta = PRESETS[quality];

  return (
    <div className={`viewer ${fullscreen ? "is-fullscreen" : ""}`} ref={rootRef}>
      <header className="viewer-toolbar">
        <button className="viewer-back" onClick={goBack} aria-label="Back to devices">
          <ArrowLeft size={19} />
        </button>
        <div className="viewer-peer">
          <div className="viewer-avatar">
            <Monitor size={18} />
          </div>
          <div className="viewer-peer-text">
            <strong>{hostname}</strong>
            <span>
              {session.peerAddr} · {monitor}
            </span>
          </div>
        </div>
        <span className="encrypted-badge">
          <LockKeyhole size={13} /> Encrypted
        </span>

        <div className="viewer-readout">
          <span className="readout">
            <em>{Math.round(stats.fps)}</em> fps
          </span>
          <span className="readout">{formatRate(stats.kbps)}</span>
          <span className="readout">
            {latency === null ? "—" : `${latency} ms`}
          </span>
        </div>

        <div className="viewer-actions">
          <select
            className="toolbar-select"
            value={quality}
            onChange={(event) => changeQuality(event.target.value as PresetId)}
            aria-label="Stream quality"
            title={qualityMeta.hint}
          >
            {Object.entries(PRESETS).map(([id, item]) => (
              <option key={id} value={id}>
                {item.label}
              </option>
            ))}
          </select>
          <button
            className={`toolbar-button ${controlWanted && stats.inputEnabled ? "active" : ""}`}
            onClick={() => {
              const next = !controlWanted;
              setControlWanted(next);
              if (!next) releaseRemoteInput();
              else stageRef.current?.focus();
            }}
            disabled={!stats.inputEnabled || !!ended}
            title={
              stats.inputEnabled
                ? controlWanted
                  ? "Pause mouse and keyboard input"
                  : "Resume mouse and keyboard input"
                : "The host disabled remote input"
            }
          >
            <MousePointer2 size={16} />
            <span>
              {!stats.inputEnabled ? "View only" : controlWanted ? "Control" : "Paused"}
            </span>
          </button>
          <button
            className="toolbar-button icon-only"
            onClick={() => void toggleFullscreen()}
            title={fullscreen ? "Exit fullscreen" : "Enter fullscreen"}
            aria-label={fullscreen ? "Exit fullscreen" : "Enter fullscreen"}
          >
            {fullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
          </button>
          <button className="toolbar-disconnect" onClick={closeViewer}>
            <PhoneOff size={15} />
            <span>Disconnect</span>
          </button>
        </div>
      </header>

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
          onMouseMove={onMouseMove}
          onMouseDown={onMouseDown}
          onMouseUp={onMouseUp}
          onContextMenu={(event) => event.preventDefault()}
        />

        {!frameReady && (
          <div className="stage-loading">
            <Loader2 size={28} className="spin" />
            <strong>Waiting for the first frame…</strong>
            <span>The host is starting its screen capture.</span>
          </div>
        )}

        {phase === "live" &&
          stats.inputEnabled &&
          controlWanted &&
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
          <span>{qualityMeta.label} stream</span>
          <span className="dot-sep">·</span>
          <span>JPEG over AES-256-GCM</span>
        </div>
        <div>
          <span>Session {session.sessionId.slice(0, 8)}</span>
          <span className="dot-sep">·</span>
          <span>LAN direct</span>
        </div>
      </footer>

      {phase === "connecting" && !ended && (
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

      {ended && (
        <div className="viewer-overlay">
          <div className="ended-card">
            <div className="ended-icon">
              <WifiOff size={26} />
            </div>
            <h2>Connection ended</h2>
            <p>{ended}</p>
            <div className="ended-meta">
              <span>{hostname}</span>
              <span className="dot-sep">·</span>
              <span>{session.peerAddr}</span>
            </div>
            <div className="ended-actions">
              <button className="button secondary" onClick={closeViewer}>
                <ArrowLeft size={16} /> Back to devices
              </button>
              <button className="button primary" onClick={() => window.location.reload()}>
                <RefreshCw size={16} /> Reload app
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
