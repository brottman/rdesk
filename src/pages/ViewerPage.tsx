import { useCallback, useEffect, useRef, useState } from "react";
import { Keyboard, Loader2, WifiOff } from "lucide-react";
import {
  PRESETS,
  formatResolution,
  presetId,
  type ConnectInfo,
} from "../lib/types";

interface ViewerStats {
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
  onClose,
  active = true,
}: {
  session: ConnectInfo;
  onClose: () => void;
  active?: boolean;
}) {
  const [phase, setPhase] = useState<"connecting" | "live">("connecting");
  const [hostname, setHostname] = useState(session.hostname);
  const [stats, setStats] = useState<ViewerStats>({
    width: session.width,
    height: session.height,
    inputEnabled: session.inputEnabled,
  });
  const [focused, setFocused] = useState(false);
  const [frameReady, setFrameReady] = useState(false);
  const [ended, setEnded] = useState<string | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [fitSupported, setFitSupported] = useState(false);

  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const aliveRef = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const endedRef = useRef(false);
  const closingRef = useRef(false);
  const frameReadyRef = useRef(false);
  const pendingFrameRef = useRef<Blob | null>(null);
  const decodingRef = useRef(false);
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const pointerRafRef = useRef<number | null>(null);
  const pressedKeysRef = useRef(new Map<string, { key: string }>());
  const pressedButtonsRef = useRef(new Set<string>());
  const inputAllowedRef = useRef(false);

  const inputAllowed = phase === "live" && !ended && stats.inputEnabled;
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

  // Tells the host how much room the remote screen actually has, so it can
  // switch the shared display to a matching mode instead of streaming a larger
  // desktop that the canvas has to scale down.
  const requestFit = useCallback(() => {
    const stage = stageRef.current;
    if (!stage || phaseRef.current !== "live" || !fitSupportedRef.current) return;
    // The canvas is inset by 52px, matching .remote-canvas in styles.css.
    const width = stage.clientWidth - 52;
    const height = stage.clientHeight - 52;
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
          width?: number;
          height?: number;
          inputEnabled?: boolean;
          enabled?: boolean;
          fitDisplay?: boolean;
          message?: string;
          reason?: string;
        };
        switch (message.type) {
          case "hello":
            if (message.hostname) setHostname(message.hostname);
            setFitSupported(!!message.fitDisplay);
            setStats((current) => ({
              ...current,
              width: message.width ?? current.width,
              height: message.height ?? current.height,
              inputEnabled: message.inputEnabled ?? current.inputEnabled,
            }));
            break;
          case "stats":
            setStats((current) => ({
              ...current,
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
    if (!ended || closingRef.current) return;
    closingRef.current = true;
    releaseRemoteInput();
    wsRef.current?.close();
    onCloseRef.current();
  }, [ended, releaseRemoteInput]);

  // Re-negotiate the remote resolution when the window, tab strip or
  // fullscreen state changes the space available to the canvas.
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const schedule = () => {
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
  }, [requestFit]);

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

  function closeViewer() {
    releaseRemoteInput();
    wsRef.current?.close();
    onClose();
  }

  const qualityMeta = PRESETS[presetId(session.preset)];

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
    </div>
  );
}
