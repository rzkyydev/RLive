import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

const OVERSCAN = 6;

/** Fixed-row-height windowed list: only the visible rows exist in the DOM. */
export function VirtualList<T>({
  items,
  rowHeight,
  getKey,
  renderRow,
  className = "",
}: {
  items: T[];
  rowHeight: number;
  getKey: (item: T) => string;
  renderRow: (item: T) => ReactNode;
  className?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(400);
  const lastFirstKey = useRef<string | null>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setHeight(el.clientHeight));
    observer.observe(el);
    setHeight(el.clientHeight);
    return () => observer.disconnect();
  }, []);

  // New items are added at the top; when scrolled down, shift the scroll position so the
  // rows being read do not jump.
  const first = items[0];
  const firstKey = first === undefined ? null : getKey(first);
  useLayoutEffect(() => {
    const el = ref.current;
    const previous = lastFirstKey.current;
    lastFirstKey.current = firstKey;
    if (!el || previous === null || previous === firstKey || el.scrollTop === 0) return;
    const index = items.findIndex((item) => getKey(item) === previous);
    if (index > 0) el.scrollTop += index * rowHeight;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [firstKey]);

  const start = Math.max(0, Math.floor(scrollTop / rowHeight) - OVERSCAN);
  const end = Math.min(items.length, Math.ceil((scrollTop + height) / rowHeight) + OVERSCAN);

  return (
    <div ref={ref} className={`overflow-y-auto ${className}`} onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}>
      <div style={{ height: items.length * rowHeight, position: "relative" }}>
        {items.slice(start, end).map((item, i) => (
          <div
            key={getKey(item)}
            style={{ position: "absolute", top: (start + i) * rowHeight, height: rowHeight, left: 0, right: 0 }}
          >
            {renderRow(item)}
          </div>
        ))}
      </div>
    </div>
  );
}
