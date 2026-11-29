import { useEffect, useState } from 'react';
import { IconServer } from 'paper-ink/icons';
import { Empty } from '@/components/UI';
import Usage from '@/components/Usage';
import { ssh, type RemoteSample, type RemoteSpace } from '@/services/ssh';
import { terminalError } from '@/services/terminal';

const pending = new Map<string, Promise<RemoteSample>>();
type Reading = { cpu: number | null; memory: RemoteSpace; disk: RemoteSpace | null; updated: Date };

function SpaceUsage({ label, space }: { label: string; space: RemoteSpace | null }) {
  return <Usage label={label} value={space ? space.used / space.total * 100 : null}
    detail={space ? `已用 ${(space.used / 1e9).toFixed(1)} / ${(space.total / 1e9).toFixed(1)} GB` : '容量暂不可用'} />;
}

export default function MonitorPanel({ serverId, name, running, visible }: {
  serverId?: string; name?: string; running: boolean; visible: boolean;
}) {
  const [reading, setReading] = useState<Reading>();
  const [error, setError] = useState('');
  const [windowVisible, setWindowVisible] = useState(!document.hidden);
  useEffect(() => {
    const update = () => setWindowVisible(!document.hidden);
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);
  useEffect(() => {
    if (!serverId || !running || !visible || !windowVisible) return;
    const id = serverId;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    let previous: RemoteSample | undefined;
    let diskDue = 0;
    async function poll() {
      // A request from a just-hidden tab can still be in flight.
      const outstanding = pending.get(id);
      if (outstanding) await outstanding.catch(() => {});
      if (stopped) return;
      const includeDisk = Date.now() >= diskDue;
      const request = ssh.monitor(id, includeDisk);
      pending.set(id, request);
      try {
        const sample = await request;
        if (stopped) return;
        const total = previous ? sample.cpuTotal - previous.cpuTotal : 0;
        const idle = previous ? sample.cpuIdle - previous.cpuIdle : 0;
        const cpu = total > 0 && idle >= 0 && idle <= total ? (total - idle) / total * 100 : null;
        previous = sample;
        if (includeDisk) diskDue = Date.now() + 30_000;
        setReading(last => ({ cpu, memory: sample.memory, disk: includeDisk ? sample.disk : last?.disk ?? null, updated: new Date() }));
        setError('');
      } catch (cause) {
        if (!stopped) setError(terminalError(cause));
      } finally {
        if (pending.get(id) === request) pending.delete(id);
        if (!stopped) timer = setTimeout(poll, 5000);
      }
    }
    void poll();
    return () => { stopped = true; clearTimeout(timer); };
  }, [serverId, running, visible, windowVisible]);

  if (!serverId || !running) return <Empty icon={<IconServer size={26}/>} title={serverId ? '连接尚未就绪或已断开' : '尚未连接服务器'} description="连接服务器后查看资源占用。"/>;
  return <section className="system-overview ssh-monitor" aria-label="服务器监控">
    <h3>{name}</h3>
    {reading && <>
      <Usage label="CPU" value={reading.cpu} detail={reading.cpu === null ? '采样中…' : undefined}/>
      <SpaceUsage label="内存" space={reading.memory}/>
      <SpaceUsage label="磁盘 /" space={reading.disk}/>
      <p className="muted">更新于 {reading.updated.toLocaleTimeString()}</p>
    </>}
    <div role="status" className="muted">{error ? `采样失败 · ${error}` : !reading ? '正在读取服务器指标…' : ''}</div>
  </section>;
}
