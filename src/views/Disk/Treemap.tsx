import { useEffect, useRef, useState } from "react";
import { Tooltip } from "paper-ink";
import type { DiskEntry } from "@/services/disk";

export function bytes(value: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  return `${Number(value.toFixed(unit ? 1 : 0))} ${units[unit]}`;
}

type Box = { x: number; y: number; w: number; h: number };
// Split along the longer edge, keeping area proportional to disk usage.
export function layout(
  items: DiskEntry[],
  box: Box,
): (Box & { entry: DiskEntry })[] {
  if (!items.length) return [];
  if (items.length === 1) return [{ ...box, entry: items[0] }];
  const total = items.reduce((sum, entry) => sum + entry.size, 0);
  let cut = 1,
    weight = items[0].size;
  while (cut < items.length - 1 && weight + items[cut].size / 2 < total / 2)
    weight += items[cut++].size;
  const ratio = weight / total;
  const { x, y, w, h } = box;
  const horizontal = w >= h;
  return [
    ...layout(
      items.slice(0, cut),
      horizontal ? { x, y, w: w * ratio, h } : { x, y, w, h: h * ratio },
    ),
    ...layout(
      items.slice(cut),
      horizontal
        ? { x: x + w * ratio, y, w: w * (1 - ratio), h }
        : { x, y: y + h * ratio, w, h: h * (1 - ratio) },
    ),
  ];
}

export default function Treemap({
  entries,
  total,
  selected,
  path,
  origin,
  scanning,
  onContextMenu,
  onHover,
  onOpen,
}: {
  path: string;
  origin: string;
  scanning: boolean;
  onContextMenu: (event: React.MouseEvent, entry: DiskEntry) => void;
  onHover: (id?: number) => void;
  entries: DiskEntry[];
  total: number;
  selected?: number;
  onOpen: (entry: DiskEntry, origin: string) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const observer = new ResizeObserver(([{ contentRect }]) =>
      setSize({ w: contentRect.width, h: contentRect.height }),
    );
    observer.observe(ref.current!);
    return () => observer.disconnect();
  }, []);
  const items = entries.slice(0, 48).filter((entry) => entry.size > 0);
  if (scanning) items.sort((a, b) => a.id - b.id);
  const rest = total - items.reduce((sum, entry) => sum + entry.size, 0);
  if (rest > 0)
    items.push({ id: -1, name: "其他项目", directory: false, size: rest });
  return (
    <div
      className="disk-map"
      style={{ transformOrigin: origin }}
      ref={ref}
      aria-label="空间占用矩形图"
    >
      {layout(items, { x: 0, y: 0, ...size }).map(({ entry, x, y, w, h }) => {
        const title = `${entry.name} · ${bytes(entry.size)}`;
        const fullPath =
          entry.id < 0
            ? "其余项目合计"
            : path.replace(/\/$/, "") + "/" + entry.name;
        const info = (
          <div className="disk-tip">
            <strong>{entry.name}</strong>
            <small>{fullPath}</small>
            <span>
              {bytes(entry.size)} · 占当前目录{" "}
              {((entry.size / total) * 100).toFixed(1)}%
              {scanning ? " · 统计中" : ""}
            </span>
          </div>
        );
        return (
          <Tooltip key={entry.id} title={info} trigger={["hover", "focus"]}>
            <button
              aria-label={title}
              aria-disabled={entry.id < 0}
              onContextMenu={(event) => {
                event.preventDefault();
                if (entry.id >= 0) onContextMenu(event, entry);
              }}
              onMouseEnter={() => onHover(entry.id)}
              onMouseLeave={() => onHover()}
              onFocus={() => onHover(entry.id)}
              onBlur={() => onHover()}
              className={selected === entry.id ? "is-selected" : ""}
              style={{
                left: x,
                top: y,
                width: w,
                height: h,
                background: `color-mix(in srgb,var(--text) ${8 + (Math.abs(entry.id) % 5) * 4}%,var(--bg))`,
              }}
              onClick={() => {
                if (entry.id >= 0)
                  onOpen(entry, `${x + w / 2}px ${y + h / 2}px`);
              }}
            >
              {w > 55 && h > 25 && <strong>{entry.name}</strong>}
              {w > 60 && h > 44 && <small>{bytes(entry.size)}</small>}
            </button>
          </Tooltip>
        );
      })}
    </div>
  );
}
