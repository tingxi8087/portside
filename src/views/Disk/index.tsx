import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useBlocker, useLocation } from "react-router-dom";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { App, Modal } from "paper-ink";
import {
  IconArrowLeft,
  IconArrowUpRight,
  IconCopy,
  IconFile,
  IconFolder,
} from "paper-ink/icons";
import RowContextMenu from "@/components/RowContextMenu";
import { quoteShellArgument } from "@/utils/shortcutCommand";
import ResizableWorkspace from "@/components/ResizableWorkspace";
import { Button, Empty, IconAction } from "@/components/UI";
import {
  disk,
  type DiskEntry,
  type Listing,
  type Snapshot,
  type Volume,
  type DeleteTarget,
} from "@/services/disk";
import { writeClipboard } from "@/services/clipboard";
import Treemap, { bytes, mapEntries } from "./Treemap";
import "./style.less";

type Crumb = { id: number; name: string };
export default function Disk() {
  const { message } = App.useApp();
  const visible = useLocation().pathname === "/disk";
  const [root, setRoot] = useState("/");
  const [job, setJob] = useState("");
  const [progress, setProgress] = useState<Snapshot>();
  const [listing, setListing] = useState<Listing>();
  const [trail, setTrail] = useState<Crumb[]>([]);
  const [origin, setOrigin] = useState("center");
  const [limit, setLimit] = useState(200);
  const [context, setContext] = useState<{
    job: string;
    id: number;
    x: number;
    y: number;
  }>();
  const [removal, setRemoval] = useState<{job: string; id: number; target: DeleteTarget}>();
  const [deleting, setDeleting] = useState(false);
  const [refreshKey, setRefreshKey] = useState(0);
  const closeContext = useCallback(() => setContext(undefined), []);
  const showContext = (event: React.MouseEvent, entry: DiskEntry) => {
    event.preventDefault();
    setContext({ job, id: entry.id, x: event.clientX, y: event.clientY });
  };
  const [selectedId, setSelectedId] = useState<number>();
  const [hover, setHover] = useState<number>();
  const [paused, setPaused] = useState(false);
  const [hidden, setHidden] = useState(document.hidden);
  const [volume, setVolume] = useState<Volume>();
  const [rate, setRate] = useState(0);
  const [notice, setNotice] = useState("");
  const [clearing, setClearing] = useState(false);
  const owner = useRef<{ id: string; started: Promise<void> } | undefined>(
    undefined,
  );
  const lastSpeed = useRef({ time: 0, files: 0 });
  const ready = isTauri();
  const dir = trail.at(-1)?.id ?? 0;
  const scanning = !!job && (!progress || progress.phase === "scanning");
  const tipId = useId();
  const items = useMemo(
    () => listing ? mapEntries(listing.entries, listing.size, scanning) : [],
    [listing, scanning],
  );
  const active = items.find((item) => item.id === hover);
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      !!owner.current &&
      currentLocation.pathname === "/disk" &&
      nextLocation.pathname !== "/disk",
  );
  const report = (cause: unknown) => message.error(String(cause));

  const clear = useCallback(async () => {
    const task = owner.current;
    if (task) {
      await task.started.catch(() => {});
      await disk.clear(task.id);
    }
    if (owner.current !== task) return;
    owner.current = undefined;
    setContext(undefined);
    setRemoval(undefined);
    setJob("");
    setProgress(undefined);
    setListing(undefined);
    setTrail([]);
    setSelectedId(undefined);
    setHover(undefined);
    setNotice("");
    setPaused(false);
    setLimit(200);
  }, []);
  useEffect(
    () => () => {
      const task = owner.current;
      if (task)
        void task.started.then(() => disk.clear(task.id)).catch(() => {});
    },
    [],
  );

  useEffect(() => {
    if (!visible || !ready) return;
    let disposed = false,
      version = 0;
    const update = async () => {
      const myVersion = ++version;
      let value = document.hidden;
      if (!value) {
        try {
          const w = getCurrentWindow();
          value = !(await w.isVisible()) || (await w.isMinimized());
        } catch {
          /* Browser previews use document visibility. */
        }
      }
      if (!disposed && myVersion === version) setHidden(value);
    };
    void update();
    document.addEventListener("visibilitychange", update);
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", update);
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
    };
  }, [visible, ready]);
  useEffect(() => {
    if (!visible || hidden || !ready) return;
    let disposed = false;
    setVolume(undefined);
    const update = () =>
      void disk
        .volume(root)
        .then((v) => {
          if (!disposed) setVolume(v);
        })
        .catch(() => {
          if (!disposed) setVolume(undefined);
        });
    update();
    const timer = setInterval(update, 10000);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [visible, hidden, ready, root]);
  useEffect(() => {
    const task = owner.current;
    if (!task || !job) return;
    let disposed = false;
    void task.started
      .then(() => {
        if (!disposed) return disk.control(job, { hidden });
      })
      .catch(() => {});
    return () => {
      disposed = true;
    };
  }, [job, hidden]);
  useEffect(() => {
    if (!job || !visible || hidden) return;
    const task = owner.current;
    let disposed = false,
      timer: ReturnType<typeof setTimeout>,
      revision: number | null = null;
    const poll = async () => {
      try {
        await task?.started;
        if (disposed) return;
        const result = await disk.list(job, dir, limit, revision);
        if (disposed) return;
        revision = result.revision;
        setProgress(result);
        if (result.view) {
          if (result.view.id !== dir) setTrail([{ id: 0, name: root }]);
          setListing(result.view);
        }
        const now = performance.now(),
          prev = lastSpeed.current;
        if (now - prev.time >= 700) {
          setRate(
            Math.max(
              0,
              Math.round(
                ((result.files - prev.files) * 1000) / (now - prev.time),
              ),
            ),
          );
          lastSpeed.current = { time: now, files: result.files };
        }
        if (
          result.phase === "scanning" ||
          (result.phase === "watching" && !paused)
        )
          timer = setTimeout(poll, result.phase === "scanning" ? 280 : 650);
      } catch (e) {
        if (!disposed) setNotice(String(e));
      }
    };
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [job, dir, limit, visible, hidden, paused, root, refreshKey]);

  const start = async () => {
    const previous = owner.current;
    const id = crypto.randomUUID();
    const started = (async () => {
      if (previous) {
        await previous.started.catch(() => {});
        await disk.clear(previous.id);
      }
      await disk.start(id, root);
    })();
    owner.current = { id, started };
    setJob(id);
    setListing(undefined);
    setProgress(undefined);
    setSelectedId(undefined);
    setPaused(false);
    setHover(undefined);
    setLimit(200);
    setTrail([{ id: 0, name: root }]);
    setNotice("");
    setRate(0);
    lastSpeed.current = { files: 0, time: performance.now() };
    try {
      await started;
    } catch (e) {
      if (owner.current?.id === id) {
        await clear();
        setNotice(String(e));
      }
    }
  };
  const pick = async () => {
    try {
      const path = await disk.pick();
      if (path && path !== root) {
        await clear();
        setRoot(path);
      }
    } catch (e) {
      report(e);
    }
  };
  const control = async (action: "stop" | "pause") => {
    try {
      await owner.current?.started;
      if (action === "stop") {
        await disk.control(job, { stop: true });
      } else {
        await disk.control(job, { paused: !paused });
        setPaused(!paused);
      }
    } catch (e) {
      report(e);
    }
  };
  const browse = (next: Crumb[], origin = "center") => {
    setOrigin(origin);
    setTrail(next);
    setLimit(200);
    setHover(undefined);
    setSelectedId(undefined);
    setListing(undefined);
  };
  const open = (entry: DiskEntry, origin = "center") => {
    if (entry.directory) browse([...trail, entry], origin);
    else setSelectedId(entry.id);
  };
  const selected = listing?.entries.find((e) => e.id === selectedId);
  const currentPath =
    selected && listing
      ? `${listing.path.replace(/\/$/, "")}/${selected.name}`
      : listing?.path;
  const phase = scanning
    ? "扫描中"
    : progress?.phase === "partial"
      ? "已停止 · 部分结果"
      : progress?.phase === "watching"
        ? paused
          ? "更新已暂停"
          : "自动更新中"
        : progress?.phase === "error"
          ? "扫描中断"
          : "扫描完成";
  return (
    <div className="page disk-page">
      <header className="disk-header">
        <div className="toolbar">
          <Button
            size="small"
            icon={<IconFolder size={15} />}
            disabled={scanning || !ready || clearing}
            onClick={() => void pick()}
          >
            选择目录
          </Button>
          <Button
            size="small"
            disabled={!ready || clearing}
            onClick={() => void (scanning ? control("stop") : start())}
          >
            {scanning ? "停止扫描" : job ? "重新扫描" : "扫描"}
          </Button>
          {progress?.phase === "watching" && (
            <Button
              size="small"
              type="text"
              onClick={() => void control("pause")}
            >
              {paused ? "继续更新" : "暂停更新"}
            </Button>
          )}
          <span className="disk-root mono" title={root}>
            {root}
          </span>
        </div>
        {volume && (
          <div className="disk-volume">
            <strong>所在磁盘</strong>
            <progress value={volume.used} max={volume.total} />
            <span>
              已用 {bytes(volume.used)} / 总计 {bytes(volume.total)}
            </span>
            <span>可用 {bytes(volume.available)}</span>
          </div>
        )}
        {listing && active && (
          <div className="disk-tip" role="tooltip" id={tipId}>
            <strong>{active.name}</strong>
            <small>
              {active.id < 0
                ? "其余项目合计"
                : listing.path.replace(/\/$/, "") + "/" + active.name}
            </small>
            <span>
              {bytes(active.size)} · 占当前目录{" "}
              {((active.size / listing.size) * 100).toFixed(1)}%
              {scanning ? " · 统计中" : ""}
            </span>
          </div>
        )}
      </header>
      <ResizableWorkspace
        label="容量排行"
        sidebar={
          <aside className="disk-ranking">
            <header>
              <strong>容量排行</strong>
              <small>{listing ? `${listing.count} 项` : ""}</small>
            </header>
            {listing && (
              <div className="disk-rows">
                {listing.entries.map((entry) => (
                  <button
                    key={entry.id}
                    className={
                      selectedId === entry.id || hover === entry.id
                        ? "is-selected"
                        : ""
                    }
                    onContextMenu={(event) => showContext(event, entry)}
                    onClick={() => open(entry)}
                    title={entry.name}
                  >
                    {entry.directory ? (
                      <IconFolder size={14} />
                    ) : (
                      <IconFile size={14} />
                    )}
                    <span>{entry.name}</span>
                    <small>{bytes(entry.size)}</small>
                    <small>
                      {listing.size
                        ? ((100 * entry.size) / listing.size).toFixed(1)
                        : 0}
                      %
                    </small>
                  </button>
                ))}
                {listing.entries.length < listing.count && (
                  <Button
                    size="small"
                    type="text"
                    onClick={() => setLimit((v) => v + 200)}
                  >
                    显示更多
                  </Button>
                )}
              </div>
            )}
          </aside>
        }
      >
        <div className="disk-body">
          {job ? (
            <>
              <nav aria-label="目录路径">
                <IconAction
                  label="返回上一级目录"
                  icon={<IconArrowLeft size={15} />}
                  disabled={trail.length < 2}
                  onClick={() => browse(trail.slice(0, -1))}
                />
                {trail.map((item, i) => (
                  <Button
                    type="text"
                    size="small"
                    className="disk-crumb"
                    key={item.id}
                    title={item.name}
                    disabled={i === trail.length - 1}
                    onClick={() => browse(trail.slice(0, i + 1))}
                  >
                    {item.name}
                  </Button>
                ))}
              </nav>
              {listing && listing.size > 0 ? (
                <Treemap
                  key={dir}
                  origin={origin}
                  tipId={tipId}
                  items={items}
                  selected={selectedId}
                  hovered={hover}
                  onHover={setHover}
                  onContextMenu={showContext}
                  onOpen={open}
                />
              ) : (
                <Empty
                  icon={<IconFolder />}
                  title={scanning ? "正在统计目录…" : "没有已统计的占用空间"}
                  description={
                    scanning ? "首批结果将在这里显示。" : "可在右侧浏览项目。"
                  }
                />
              )}
              {currentPath && (
                <footer>
                  <span title={currentPath}>{currentPath}</span>
                  <IconAction
                    label="复制路径"
                    icon={<IconCopy size={14} />}
                    onClick={() =>
                      void writeClipboard(currentPath).catch(report)
                    }
                  />
                  <IconAction
                    label="在 Finder 中显示"
                    icon={<IconArrowUpRight size={15} />}
                    onClick={() =>
                      void disk.reveal(job, selected?.id ?? dir).catch(report)
                    }
                  />
                </footer>
              )}
            </>
          ) : (
            <Empty
              icon={<IconFolder />}
              title="分析本地目录"
              description={
                ready
                  ? "选择目录后点「扫描」，查看文件和子目录的空间占用。"
                  : "请在桌面应用中扫描本地目录。"
              }
            />
          )}
          {job && (
            <div className={`disk-status ${scanning ? "scanning" : ""}`}>
              <b>{phase}</b>
              <span>
                {(progress?.files ?? 0).toLocaleString()} 个文件 ·{" "}
                {bytes(progress?.bytes ?? 0)}
              </span>
              {scanning && (
                <>
                  <span>{rate.toLocaleString()} 文件/秒</span>
                  <small title={progress?.current}>{progress?.current}</small>
                </>
              )}
              {!!progress?.skipped && <small>跳过 {progress.skipped} 项</small>}
            </div>
          )}
          {(notice || progress?.warning) && (
            <div className="disk-notice" role="status">
              {notice || progress?.warning}
            </div>
          )}
        </div>
      </ResizableWorkspace>
      {visible && context && context.job === job && (
        <RowContextMenu
          key={`${context.id}:${context.x}:${context.y}`}
          point={context}
          onClose={closeContext}
          items={[
            { key: "path", label: "复制目录" },
            { key: "remove", label: "复制删除命令" },
            { key: "delete", label: "删除", danger: true },
          ]}
          onAction={async (key) => {
            try {
              if (key === "delete") {
                const target = await disk.deleteTarget(context.job, context.id);
                if (owner.current?.id === context.job) setRemoval({ job: context.job, id: context.id, target });
                return;
              }
              const path = await disk.path(context.job, context.id);
              await writeClipboard(
                key === "remove"
                  ? `rm -rf -- ${quoteShellArgument(path)}`
                  : path,
              );
              message.success(
                key === "remove" ? "删除命令已复制" : "路径已复制",
              );
            } catch (error) {
              report(error);
            }
          }}
        />
      )}
      <Modal
        open={!!removal && removal.job === job && visible}
        centered
        title="永久删除这个项目？"
        okText="永久删除"
        cancelText="取消"
        okButtonProps={{ danger: true }}
        confirmLoading={deleting}
        onCancel={() => { if (!deleting) setRemoval(undefined); }}
        onOk={async () => {
          if (!removal || deleting) return;
          setDeleting(true);
          try {
            await disk.deleteEntry(removal.job, removal.id, removal.target);
            setSelectedId(current => current === removal.id ? undefined : current);
            setHover(undefined);
            setRefreshKey(value => value + 1);
            message.success("已永久删除");
          } catch (error) {
            report(error);
          } finally {
            setDeleting(false);
            setRemoval(undefined);
          }
        }}
      >
        此操作会跳过废纸篓，无法撤销。
        {removal?.target.directory && "目录中的所有内容也将被永久删除。"}
        <p className="disk-delete-path">{removal?.target.path}</p>
      </Modal>
      <Modal
        open={blocker.state === "blocked"}
        centered
        title="离开磁盘分析？"
        okText="离开并清除"
        cancelText="留在磁盘"
        confirmLoading={clearing}
        onCancel={() => {
          if (!clearing) blocker.reset?.();
        }}
        onOk={async () => {
          setClearing(true);
          try {
            await clear();
            blocker.proceed?.();
          } catch (e) {
            report(e);
          } finally {
            setClearing(false);
          }
        }}
      >
        {scanning
          ? "离开将停止扫描，并清除本次结果。"
          : "离开将停止更新，并清除本次结果。"}
      </Modal>
    </div>
  );
}
