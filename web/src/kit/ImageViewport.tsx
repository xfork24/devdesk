import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import "./image-viewport.css";

const fit = { scale: 1, x: 0, y: 0 };
const clamp = (v: number, limit: number) =>
  Math.min(limit, Math.max(-limit, v));

/** Children share a single coordinate system, including any image annotations. */
export function ImageViewport({
  children,
  selecting = false,
  tools,
  focus,
}: {
  children: ReactNode;
  selecting?: boolean;
  tools?: ReactNode;
  focus?: readonly [number, number, number, number];
}) {
  const [view, setView] = useState(fit);
  const viewport = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLDivElement>(null);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const hold = useRef<number | undefined>(undefined);
  const pan = useCallback((scale: number, x: number, y: number) => {
    const frame = viewport.current;
    const image = source.current;
    if (!frame || !image) return fit;
    // Keep a visible strip at each edge so the image can always be recovered.
    const edge = (a: number, b: number) =>
      (a + b * scale) / 2 - Math.min(32, a / 2, (b * scale) / 2);
    return {
      scale,
      x: clamp(x, edge(frame.clientWidth, image.clientWidth)),
      y: clamp(y, edge(frame.clientHeight, image.clientHeight)),
    };
  }, []);
  const zoom = useCallback(
    (factor: number, x = 0, y = 0) => {
      setView((last) => {
        const scale = Math.max(0.1, Math.min(32, last.scale * factor));
        const ratio = scale / last.scale;
        return pan(scale, x + (last.x - x) * ratio, y + (last.y - y) * ratio);
      });
    },
    [pan],
  );
  function stop() {
    window.clearInterval(hold.current);
    hold.current = undefined;
  }
  useEffect(() => {
    const frame = viewport.current!;
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey || !event.deltaY) return;
      event.preventDefault();
      const rect = frame.getBoundingClientRect();
      const delta = event.deltaY * (event.deltaMode === 0 ? 1 : 16);
      zoom(
        Math.exp(-clamp(delta, 200) / 500),
        event.clientX - rect.left - rect.width / 2,
        event.clientY - rect.top - rect.height / 2,
      );
    }
    frame.addEventListener("wheel", wheel, { passive: false });
    return () => {
      stop();
      frame.removeEventListener("wheel", wheel);
    };
  }, [zoom]);
  function button(direction: number) {
    return (
      <button
        type="button"
        aria-label={direction > 0 ? "放大" : "缩小"}
        onPointerDown={(e) => {
          if (e.button !== 0 || !e.isPrimary) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          stop();
          zoom(1.15 ** direction);
          hold.current = window.setInterval(() => zoom(1.035 ** direction), 35);
        }}
        onLostPointerCapture={stop}
        onPointerUp={stop}
        onPointerCancel={stop}
        onBlur={stop}
        onClick={(e) => {
          if (!e.detail) zoom(1.15 ** direction);
        }}
      >
        {direction > 0 ? "+" : "−"}
      </button>
    );
  }
  return (
    <div className="image-viewport">
      <div className="image-tools">
        {button(-1)}
        <span>{Math.round(view.scale * 100)}%</span>
        {button(1)}
        <button type="button" onClick={() => setView(fit)}>
          查看全图
        </button>
        {focus && (
          <button
            type="button"
            onClick={() => {
              const node = source.current!;
              const scale = Math.max(2, view.scale);
              setView(
                pan(
                  scale,
                  (0.5 - focus[0] - focus[2] / 2) * node.clientWidth * scale,
                  (0.5 - focus[1] - focus[3] / 2) * node.clientHeight * scale,
                ),
              );
            }}
          >
            定位字段
          </button>
        )}
        {tools}
      </div>
      <div
        className="mr-scroll"
        ref={viewport}
        data-selecting={selecting}
        onPointerDown={(e) => {
          if (selecting || !e.isPrimary || e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = {
            id: e.pointerId,
            x: e.clientX - view.x,
            y: e.clientY - view.y,
          };
        }}
        onPointerMove={(e) => {
          const from = drag.current;
          if (from?.id !== e.pointerId) return;
          setView(pan(view.scale, e.clientX - from.x, e.clientY - from.y));
        }}
        onLostPointerCapture={(e) => {
          if (drag.current?.id === e.pointerId) drag.current = null;
        }}
      >
        <div
          className="mr-source"
          ref={source}
          style={{
            transform: `translate(${view.x}px, ${view.y}px) scale(${view.scale})`,
          }}
        >
          {children}
        </div>
      </div>
    </div>
  );
}
